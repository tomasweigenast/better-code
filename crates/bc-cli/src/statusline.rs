//! `bcode statusline`: Claude Code's status line in our sessions. Reports what it
//! gets (context, cost, model) to the core, and prints the line that the user
//! would see without us.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use bc_client::Client;
use bc_proto::Request;
use serde_json::Value;

use crate::hook::{FAST, read_payload, run_id, session};
use crate::output::print;

/// For the user's own command.
const USER_LIMIT: Duration = Duration::from_secs(2);

pub fn run() {
    let payload = read_payload();
    let Ok(json) = serde_json::from_slice::<Value>(&payload) else { return };
    let started = Instant::now();
    let (tx, reported) = channel::<()>();
    if let Some(session) = session() {
        let payload = json.clone();
        // While the line is made, so that the wait does not add up.
        thread::spawn(move || {
            let _ = Client::connect()
                .and_then(|mut c| c.request(&Request::StatusLine { session, run: run_id(), payload }));
            drop(tx);
        });
    } else {
        drop(tx);
    }
    let line = user_command(&settings_files(&json)).and_then(|command| run_user_command(&command, payload));
    let _ = match line {
        Some(line) => print(&line),
        None => print(&format!("{}\n", default_line(&json))),
    };
    let _ = reported.recv_timeout(FAST.saturating_sub(started.elapsed()));
}

/// Where the user may have configured a status line, the most specific first.
fn settings_files(payload: &Value) -> Vec<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let reported = || payload.pointer("/workspace/project_dir")?.as_str().map(PathBuf::from);
    let project = var("CLAUDE_PROJECT_DIR").or_else(reported);
    let user = var("CLAUDE_CONFIG_DIR").or_else(|| Some(std::env::home_dir()?.join(".claude")));
    let mut files = Vec::new();
    if let Some(dir) = project {
        files.extend(["settings.local.json", "settings.json"].map(|f| dir.join(".claude").join(f)));
    }
    files.extend(user.map(|dir| dir.join("settings.json")));
    files
}

/// The status line command of the first file that has one that is not ours,
/// which would run itself forever.
fn user_command(files: &[impl AsRef<Path>]) -> Option<String> {
    files.iter().find_map(|file| {
        let settings: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
        let command = settings.pointer("/statusLine/command")?.as_str()?;
        let ours = command.contains("bcode") && command.contains(" statusline");
        (!command.is_empty() && !ours).then(|| command.to_owned())
    })
}

/// What the user's command prints, if it works and is quick enough.
fn run_user_command(command: &str, payload: Vec<u8>) -> Option<String> {
    let mut shell = Command::new("sh");
    shell.args(["-c", command]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut shell, 0);
    let mut child = shell.spawn().ok()?;
    let (mut stdin, mut stdout) = (child.stdin.take()?, child.stdout.take()?);
    // On threads: it may not read its input, or leave something running that
    // keeps its output open.
    thread::spawn(move || stdin.write_all(&payload));
    let (tx, output) = channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let read = stdout.read_to_end(&mut text);
        tx.send(read.map(|_| String::from_utf8_lossy(&text).into_owned()))
    });
    let Ok(output) = output.recv_timeout(USER_LIMIT) else {
        kill(&mut child);
        return None;
    };
    child.wait().ok()?.success().then_some(output.ok()?)
}

fn kill(child: &mut Child) {
    // The group, because the shell usually waits for the program that hangs.
    // SAFETY: the child was not waited for, so its id is still its own.
    #[cfg(unix)]
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
}

/// E.g. "bcode · Opus · ctx 42% · $0.12".
fn default_line(payload: &Value) -> String {
    let number = |path: &str| payload.pointer(path).and_then(Value::as_f64);
    let mut parts = vec!["bcode".to_owned()];
    parts.extend(payload.pointer("/model/display_name").and_then(Value::as_str).map(str::to_owned));
    let context = number("/context_window/used_percentage").or_else(|| {
        let size = number("/context_window/context_window_size").filter(|s| *s > 0.0)?;
        let usage = payload.pointer("/context_window/current_usage")?.as_object()?;
        let used = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
            .iter()
            .filter_map(|key| usage.get(*key)?.as_f64());
        Some(100.0 * used.sum::<f64>() / size)
    });
    parts.extend(context.map(|c| format!("ctx {c:.0}%")));
    parts.extend(number("/cost/total_cost_usd").filter(|c| *c > 0.0).map(|c| format!("${c:.2}")));
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn default_lines() {
        let usage = json!({"input_tokens": 30000, "cache_read_input_tokens": 20000});
        for (payload, line) in [
            (json!({}), "bcode"),
            (json!({"model": {"display_name": "Opus"}, "cost": {"total_cost_usd": 0}}), "bcode · Opus"),
            (json!({"context_window": {"used_percentage": 41.6}}), "bcode · ctx 42%"),
            (
                json!({
                    "model": {"display_name": "Opus"},
                    "cost": {"total_cost_usd": 1.5},
                    "context_window": {"context_window_size": 200000, "current_usage": usage},
                }),
                "bcode · Opus · ctx 25% · $1.50",
            ),
            (json!({"context_window": {"context_window_size": 0, "current_usage": usage}}), "bcode"),
            (json!({"context_window": {"context_window_size": 200000, "current_usage": null}}), "bcode"),
        ] {
            assert_eq!(default_line(&payload), line);
        }
    }

    #[test]
    fn finds_the_command_of_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let ours = file("ours", r#"{"statusLine":{"command":"\"/usr/bin/bcode\" statusline"}}"#);
        let other = file("other", r#"{"statusLine":{"type":"command","command":"mine"}}"#);
        let none = file("none", "{}");
        let broken = file("broken", "{");
        let missing = dir.path().join("missing");
        assert_eq!(user_command(&[&missing, &broken, &none, &ours, &other]).as_deref(), Some("mine"));
        assert_eq!(user_command(&[ours]), None);
    }

    #[cfg(unix)]
    #[test]
    fn runs_the_command_of_the_user() {
        let run = |command: &str| run_user_command(command, b"{\"a\":1}".to_vec());
        assert_eq!(run("printf 'mine: '; cat").as_deref(), Some("mine: {\"a\":1}"));
        assert_eq!(run("echo x; exit 3"), None);
        let started = Instant::now();
        assert_eq!(run("sleep 30; echo late"), None);
        assert!(started.elapsed() < USER_LIMIT * 2);
    }
}
