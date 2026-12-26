//! The port that Claude Code exports its telemetry to: OTLP over HTTP, on this
//! machine only. A small HTTP/1.1 server over std, because what it has to
//! understand is a few requests from one program.
//!
//! The endpoint has a random token as its first path segment, so that a web
//! page cannot post to it. If the port cannot be had, the sessions go on
//! without telemetry.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use bc_domain::otel;
use serde_json::json;

use crate::{Core, log};

/// What an export may weigh. Claude Code sends a few kilobytes.
const BODY_MAX: usize = 8 << 20;
const HEAD_MAX: usize = 16 << 10;
const CONNECTIONS_MAX: usize = 16;
const REQUESTS_MAX: usize = 1000;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_TIME: Duration = Duration::from_secs(120);
/// How long to wait after a connection that could not be accepted.
const RETRY: Duration = Duration::from_millis(100);

/// The receiver, which ends when this is dropped with its core.
pub(crate) struct Receiver {
    endpoint: String,
    address: SocketAddr,
}

impl Drop for Receiver {
    /// The thread is waiting for a connection: this one makes it look at
    /// whether the core is still there.
    fn drop(&mut self) {
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
    }
}

impl Core {
    /// The endpoint of the receiver, which starts with the first session that
    /// needs it. `None` if it cannot start.
    pub(crate) fn telemetry_endpoint(self: &Arc<Self>) -> Option<String> {
        let receiver = self.telemetry.get_or_init(|| start(Arc::downgrade(self)));
        receiver.as_ref().map(|receiver| receiver.endpoint.clone())
    }
}

fn start(core: Weak<Core>) -> Option<Receiver> {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(e) => {
            log!("telemetry is off: {e}");
            return None;
        }
    };
    let address = listener.local_addr().ok()?;
    let token = uuid::Uuid::new_v4().simple().to_string();
    let endpoint = format!("http://{address}/{token}");
    let spawned =
        thread::Builder::new().name("telemetry".into()).spawn(move || accept(core, listener, &token));
    match spawned {
        Ok(_) => Some(Receiver { endpoint, address }),
        Err(e) => {
            log!("telemetry is off: {e}");
            None
        }
    }
}

/// Serves until the core is gone.
fn accept(core: Weak<Core>, listener: TcpListener, token: &str) {
    let open = Arc::new(AtomicUsize::new(0));
    let token = Arc::new(token.to_owned());
    loop {
        // Waits as long as it takes, without using the CPU: [`Receiver`] ends the wait.
        let accepted = listener.accept();
        if core.strong_count() == 0 {
            return;
        }
        match accepted {
            Ok((stream, _)) if open.load(Ordering::Relaxed) < CONNECTIONS_MAX => {
                open.fetch_add(1, Ordering::Relaxed);
                let (core, token, count) = (core.clone(), Arc::clone(&token), Arc::clone(&open));
                let spawned = thread::Builder::new().name("telemetry-client".into()).spawn(move || {
                    let _ = connection(&core, stream, &token);
                    count.fetch_sub(1, Ordering::Relaxed);
                });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::Relaxed);
                }
            }
            // Too many at once: the newcomer is dropped, and Claude Code tries again later.
            Ok(_) => {}
            Err(_) => thread::sleep(RETRY),
        }
    }
}

/// What one request needs to be answered.
struct Request {
    method: String,
    path: String,
    keep_alive: bool,
    body: Vec<u8>,
}

/// Why a request is not read: nobody is left to answer, or this is the answer.
#[derive(Debug, PartialEq)]
enum Failure {
    Closed,
    /// The status, and a message. The connection ends after it.
    Respond(u16, String),
}

fn connection(core: &Weak<Core>, stream: TcpStream, token: &str) -> std::io::Result<()> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    let started = Instant::now();
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    for _ in 0..REQUESTS_MAX {
        if started.elapsed() > CONNECTION_TIME {
            break;
        }
        let request = match read_request(&mut reader, &mut writer) {
            Ok(request) => request,
            Err(Failure::Closed) => break,
            Err(Failure::Respond(status, message)) => {
                write_response(&mut writer, status, &json!({"error": message}).to_string(), false)?;
                break;
            }
        };
        let (status, body) = respond(core, token, &request);
        let keep_alive = request.keep_alive;
        write_response(&mut writer, status, &body, keep_alive)?;
        if !keep_alive {
            break;
        }
    }
    Ok(())
}

/// Answers a request: its status, and the body.
fn respond(core: &Weak<Core>, token: &str, request: &Request) -> (u16, String) {
    if request.method != "POST" {
        return (405, json!({"error": "method not allowed"}).to_string());
    }
    // The path is `/<token>/v1/...`: any other is not for us.
    let rest = request.path.strip_prefix('/').and_then(|path| path.strip_prefix(token));
    let Some(rest) = rest.filter(|rest| rest.starts_with('/')) else {
        return (404, json!({"error": "not found"}).to_string());
    };
    let samples = match rest {
        "/v1/metrics" => otel::metrics(&request.body),
        "/v1/logs" => otel::logs(&request.body),
        // Not used: accepted and ignored.
        "/v1/traces" => Ok(vec![]),
        _ => return (404, json!({"error": "not found"}).to_string()),
    };
    match samples {
        Ok(samples) => match core.upgrade() {
            Some(core) => {
                core.telemetry(samples);
                (200, "{}".into())
            }
            None => (503, json!({"error": "the core is stopping"}).to_string()),
        },
        Err(message) => (400, json!({"error": message}).to_string()),
    }
}

fn read_request(reader: &mut BufReader<TcpStream>, writer: &mut TcpStream) -> Result<Request, Failure> {
    let mut head_left = HEAD_MAX;
    let start = line(reader, &mut head_left)?;
    let mut parts = start.split_whitespace();
    let (Some(method), Some(path), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Failure::Respond(400, "the request line is not HTTP".into()));
    };
    let mut connection = String::new();
    let (mut length, mut chunked, mut expect) = (None, false, false);
    loop {
        let header = line(reader, &mut head_left)?;
        if header.trim().is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(':') else { continue };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                let parsed =
                    value.parse::<usize>().map_err(|_| Failure::Respond(400, "bad length".into()))?;
                length = Some(parsed);
            }
            "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
            "connection" => connection = value.to_ascii_lowercase(),
            "expect" => expect = value.eq_ignore_ascii_case("100-continue"),
            _ => {}
        }
    }
    let keep_alive = match version {
        "HTTP/1.0" => connection == "keep-alive",
        _ => connection != "close",
    };
    let body = if chunked {
        if expect {
            write_continue(writer)?;
        }
        read_chunked(reader)?
    } else if let Some(length) = length {
        if length > BODY_MAX {
            return Err(Failure::Respond(413, "the body is too large".into()));
        }
        if expect {
            write_continue(writer)?;
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).map_err(|_| Failure::Closed)?;
        body
    } else {
        vec![]
    };
    Ok(Request { method: method.into(), path: path.into(), keep_alive, body })
}

/// One line, of at most what `left` says, which it takes away.
fn line(reader: &mut impl BufRead, left: &mut usize) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    let read =
        reader.by_ref().take(*left as u64 + 1).read_until(b'\n', &mut bytes).map_err(|_| Failure::Closed)?;
    if read == 0 {
        return Err(Failure::Closed);
    }
    if bytes.len() > *left {
        return Err(Failure::Respond(400, "the head is too long".into()));
    }
    *left -= bytes.len();
    if bytes.last() != Some(&b'\n') {
        return Err(Failure::Closed);
    }
    Ok(String::from_utf8_lossy(&bytes).trim_end().to_owned())
}

fn read_chunked(reader: &mut impl BufRead) -> Result<Vec<u8>, Failure> {
    let mut body = Vec::new();
    loop {
        let mut left = 1024;
        let size = line(reader, &mut left)?;
        let size = size.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size, 16).map_err(|_| Failure::Respond(400, "bad chunk".into()))?;
        if size == 0 {
            // Trailers, up to the empty line.
            let mut left = HEAD_MAX;
            while !line(reader, &mut left)?.is_empty() {}
            return Ok(body);
        }
        if body.len() + size > BODY_MAX {
            return Err(Failure::Respond(413, "the body is too large".into()));
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..]).map_err(|_| Failure::Closed)?;
        // The line break after the data.
        let mut left = 2;
        line(reader, &mut left)?;
    }
}

fn write_continue(writer: &mut TcpStream) -> Result<(), Failure> {
    writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").map_err(|_| Failure::Closed)
}

fn write_response(writer: &mut TcpStream, status: u16, body: &str, keep_alive: bool) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Service Unavailable",
    };
    let connection = if keep_alive { "keep-alive" } else { "close" };
    write!(
        writer,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {connection}\r\n\r\n{body}",
        body.len()
    )?;
    writer.flush()
}

/// What makes a session's `claude` export its telemetry to `endpoint`, with
/// the ids that its points come back with. Nothing when the user has
/// OpenTelemetry of their own: it stays theirs.
pub(crate) fn env(
    user: &[(String, String)],
    endpoint: &str,
    session: &str,
    run: u64,
) -> Vec<(String, String)> {
    let theirs =
        user.iter().any(|(name, _)| name.starts_with("OTEL_") || name == "CLAUDE_CODE_ENABLE_TELEMETRY");
    if theirs {
        return vec![];
    }
    [
        ("CLAUDE_CODE_ENABLE_TELEMETRY", "1".to_owned()),
        ("OTEL_METRICS_EXPORTER", "otlp".into()),
        ("OTEL_LOGS_EXPORTER", "otlp".into()),
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json".into()),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", endpoint.into()),
        ("OTEL_METRIC_EXPORT_INTERVAL", "5000".into()),
        ("OTEL_LOGS_EXPORT_INTERVAL", "2000".into()),
        ("OTEL_RESOURCE_ATTRIBUTES", format!("bc.session_id={session},bc.run={run}")),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

/// The `env` of Claude Code's settings that apply to a session in `cwd`: the
/// user's own file in the config dir, and the `.claude` settings of the folder
/// and of its parents. Later ones win, as Claude Code reads them.
pub(crate) fn settings_env(config_dir: &Path, cwd: &Path) -> Vec<(String, String)> {
    let mut files = vec![config_dir.join("settings.json")];
    for dir in cwd.ancestors() {
        files.push(dir.join(".claude/settings.json"));
        files.push(dir.join(".claude/settings.local.json"));
    }
    files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .flat_map(|text| env_of_settings(&text))
        .collect()
}

/// The string values of the `env` object of a settings file.
fn env_of_settings(text: &str) -> Vec<(String, String)> {
    let Ok(settings) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    let Some(env) = settings.get("env").and_then(|env| env.as_object()) else { return vec![] };
    env.iter().filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_of_settings_files_counts_as_the_users_own() {
        let file = r#"{"env": {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://x", "N": 3}, "model": "opus"}"#;
        assert_eq!(env_of_settings(file), [("OTEL_EXPORTER_OTLP_ENDPOINT".into(), "http://x".into())]);
        assert!(env_of_settings("not json").is_empty());
        assert!(env_of_settings(r#"{"env": []}"#).is_empty());
        let theirs = env_of_settings(r#"{"env": {"CLAUDE_CODE_ENABLE_TELEMETRY": "0"}}"#);
        assert!(env(&theirs, "http://127.0.0.1:1/t", "k", 1).is_empty());
    }

    #[test]
    fn a_session_gets_its_ids_unless_the_user_has_telemetry() {
        let env = env(&[("PATH".into(), "/bin".into())], "http://127.0.0.1:1/t", "k3f9", 42);
        assert!(env.contains(&("OTEL_RESOURCE_ATTRIBUTES".into(), "bc.session_id=k3f9,bc.run=42".into())));
        assert!(env.contains(&("OTEL_EXPORTER_OTLP_ENDPOINT".into(), "http://127.0.0.1:1/t".into())));
        let theirs = [("OTEL_EXPORTER_OTLP_ENDPOINT".into(), "http://elsewhere".into())];
        assert!(env_of(&theirs).is_empty());
        assert!(env_of(&[("CLAUDE_CODE_ENABLE_TELEMETRY".into(), "0".into())]).is_empty());
    }

    fn env_of(user: &[(String, String)]) -> Vec<(String, String)> {
        env(user, "http://127.0.0.1:1/t", "s", 1)
    }

    #[test]
    fn a_body_that_comes_after_its_head_is_read() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // No core: a body that was read is answered with 503, one that was lost is not answered.
            connection(&Weak::new(), stream, "tok")
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let body = "{\"resourceMetrics\":[]}";
        write!(
            client,
            "POST /tok/v1/metrics HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        client.write_all(body.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer:?}");
        server.join().unwrap().unwrap();
    }

    #[test]
    fn the_receiver_ends_with_its_core() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::Config {
            home: dir.path().to_owned(),
            claude: vec!["false".into()],
            claude_dir: dir.path().join("claude-dir"),
            shell: "/bin/sh".into(),
            bc: dir.path().join("bcode"),
            env: Some(vec![]),
            silent_start: Duration::from_secs(3600),
            idle_timeout: None,
            settle: Duration::ZERO,
            clear_timeout: Duration::from_secs(1),
            caffeinate: None,
            telegram_api: String::new(),
        };
        let core = Core::open(config).unwrap();
        core.telemetry_endpoint().unwrap();
        let address = core.telemetry.get().unwrap().as_ref().unwrap().address;
        assert!(TcpStream::connect(address).is_ok());
        drop(core);
        let started = Instant::now();
        // Not by connecting, which would wake it: its port is free again.
        while TcpListener::bind(address).is_err() {
            assert!(started.elapsed() < Duration::from_secs(10), "it still has its port");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_head_is_limited() {
        let mut reader = BufReader::new(&b"this line is longer than ten bytes\n"[..]);
        let mut left = 10;
        assert_eq!(line(&mut reader, &mut left), Err(Failure::Respond(400, "the head is too long".into())));
    }

    #[test]
    fn chunked_bodies_are_read_and_limited() {
        let mut reader = BufReader::new(&b"4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\nTrailer: x\r\n\r\n"[..]);
        assert_eq!(read_chunked(&mut reader).unwrap(), b"Wikipedia");
        let text = format!("{:x}\r\n", BODY_MAX + 1);
        let mut reader = BufReader::new(text.as_bytes());
        assert_eq!(read_chunked(&mut reader), Err(Failure::Respond(413, "the body is too large".into())));
    }
}
