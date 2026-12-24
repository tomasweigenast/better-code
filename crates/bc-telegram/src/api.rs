//! Talks to Telegram, with `/usr/bin/curl` as `bc-app` does for updates.
//!
//! The token is in the URL, so the URL and the JSON body go to curl through
//! stdin, as a curl config. Neither is ever in argv, and every error text is
//! redacted before it leaves this module.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{BotInfo, Button, Buttons, Call, CallError, Icon, Incoming, Look, Outcome, Press, Sender as Who};

const CURL: &str = "/usr/bin/curl";
/// Telegram holds a `getUpdates` this long before it answers.
pub const POLL_SECS: u64 = 50;
/// The most curl waits for a `getUpdates`: the poll, and some margin.
const POLL_MAX_SECS: u64 = POLL_SECS + 20;
const CALL_MAX_SECS: u64 = 30;
/// Files are bigger than messages.
const UPLOAD_MAX_SECS: u64 = 120;
const CONNECT_SECS: u64 = 10;
/// Tries after the first, for what is safe to try again.
const RETRIES: u32 = 3;
/// How often a waiting thread looks at the stop flag.
const CHECK_EVERY: Duration = Duration::from_millis(10);
/// Local tests talk plain HTTP to a server on this address, and nothing else.
const LOCAL: &str = "http://127.0.0.1:";

/// Why a request got no result. `Telegram` is an answer; the others are not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The client was stopped while it waited.
    Stopped,
    /// curl failed. `before_send` means the request surely never left: the
    /// host could not be found or reached, so a retry cannot duplicate it.
    Network { before_send: bool, reason: String },
    /// Telegram answered with an error. Redacted.
    Telegram { status: u16, description: String, retry_after: Option<u64> },
    /// Telegram answered, but not as the API says it does.
    Bad(String),
}

/// A client of one bot. Cheap to clone: the clones share the stop flag and
/// the icons.
#[derive(Clone)]
pub struct Api {
    inner: Arc<Inner>,
}

struct Inner {
    /// `https://api.telegram.org`, or a local test server.
    base: String,
    token: String,
    stop: Arc<AtomicBool>,
    /// Emoji and custom emoji id of the topic icons, once asked for.
    icons: Mutex<Option<Vec<(String, String)>>>,
}

impl Api {
    /// `base` has no trailing slash. Requests stop when `stop` is set.
    pub fn new(base: &str, token: &str, stop: Arc<AtomicBool>) -> Self {
        let inner = Inner {
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            stop,
            icons: Mutex::new(None),
        };
        Self { inner: Arc::new(inner) }
    }

    pub fn stopped(&self) -> bool {
        self.inner.stop.load(Ordering::SeqCst)
    }

    /// Who the bot is, and whether it has topics in private chats.
    pub fn get_me(&self) -> Result<BotInfo, Failure> {
        let value = self.request("getMe", &json!({}), CALL_MAX_SECS)?;
        let username = value.get("username").and_then(Value::as_str);
        let Some(username) = username else {
            return Err(Failure::Bad("getMe gave no username".into()));
        };
        let topics = value.get("has_topics_enabled").and_then(Value::as_bool).unwrap_or(false);
        Ok(BotInfo { username: username.to_owned(), topics })
    }

    /// Turns on the forum topic mode in private chats. The caller asks
    /// [`Api::get_me`] again to see whether it took.
    pub fn enable_topics(&self) -> Result<(), Failure> {
        self.request("setMySettings", &json!({"has_topics_enabled": true}), CALL_MAX_SECS).map(drop)
    }

    /// A webhook would stop `getUpdates` from working. Nothing pending is dropped.
    pub fn delete_webhook(&self) -> Result<(), Failure> {
        self.request("deleteWebhook", &json!({"drop_pending_updates": false}), CALL_MAX_SECS).map(drop)
    }

    /// Long polling from `offset`. Gives the messages and button presses
    /// that were understood, and the offset after all of the updates (`None`
    /// if there were none). Updates that are not understood are skipped.
    pub fn get_updates(&self, offset: i64) -> Result<(Vec<Incoming>, Option<i64>), Failure> {
        let body = json!({
            "offset": offset,
            "timeout": POLL_SECS,
            "limit": 100,
            "allowed_updates": ["message", "callback_query"],
        });
        let value = self.request("getUpdates", &body, POLL_MAX_SECS)?;
        parse_updates(&value).ok_or_else(|| Failure::Bad("getUpdates gave no list".into()))
    }

    /// Does one call, retrying what is safe to retry. `chat` is the chat of
    /// the call; the bot's messages are all in one private chat.
    pub fn perform(&self, chat: i64, call: &Call) -> Result<Outcome, CallError> {
        let mut plain = false;
        let mut tries = 0;
        loop {
            let failure = match self.attempt(chat, call, plain) {
                Ok(outcome) => return Ok(outcome),
                Err(failure) => failure,
            };
            match &failure {
                Failure::Telegram { status: 400, description, .. } if is_not_modified(description) => {
                    // The text is already there: what was asked is done.
                    return Ok(Outcome::Ok);
                }
                // Telegram refuses the markup of the text: the same text
                // goes again without it, so that nothing is lost.
                Failure::Telegram { status: 400, description, .. }
                    if !plain && description.to_lowercase().contains("parse entities") =>
                {
                    plain = true;
                    continue;
                }
                Failure::Telegram { status: 403, .. } => return Err(CallError::Blocked),
                Failure::Telegram { status: 400 | 404, description, .. } if is_gone(description) => {
                    return Err(CallError::Gone);
                }
                _ => {}
            }
            // Flood control: Telegram says how long to wait. Nothing was done.
            if let Failure::Telegram { status: 429, retry_after, .. } = &failure {
                if tries >= RETRIES {
                    return Err(CallError::Failed(describe(&failure)));
                }
                tries += 1;
                if self.sleep(Duration::from_secs(retry_after.unwrap_or(1))).is_err() {
                    return Err(CallError::Failed("stopped".into()));
                }
                continue;
            }
            if let Failure::Telegram { status, description, .. } = &failure
                && (400..500).contains(status)
                && !matches!(status, 401 | 429)
            {
                return Err(CallError::Refused(description.clone()));
            }
            let retry = match &failure {
                // A message whose answer was lost, or that broke halfway in
                // Telegram, may be sent twice: only a failure before the
                // request left is retried for it.
                Failure::Telegram { status, .. } => *status >= 500 && is_repeatable(call),
                Failure::Network { before_send, .. } => *before_send || is_repeatable(call),
                _ => false,
            };
            if !retry || tries >= RETRIES {
                return match failure {
                    Failure::Stopped => Err(CallError::Failed("stopped".into())),
                    Failure::Telegram { status, .. } if status >= 500 && !is_repeatable(call) => {
                        Err(CallError::Unknown(describe(&failure)))
                    }
                    Failure::Network { before_send: false, .. } | Failure::Bad(_) => {
                        Err(CallError::Unknown(describe(&failure)))
                    }
                    other => Err(CallError::Failed(describe(&other))),
                };
            }
            tries += 1;
            // Backoff: 1, 2, 4 seconds.
            if self.sleep(Duration::from_secs(1 << (tries - 1))).is_err() {
                return Err(CallError::Failed("stopped".into()));
            }
        }
    }

    /// One try of a call, with the plain text of it if `plain`.
    fn attempt(&self, chat: i64, call: &Call, plain: bool) -> Result<Outcome, Failure> {
        match call {
            Call::Send { topic, reply_to, html, buttons, silent } => {
                let mut body = with_text(
                    json!({
                        "chat_id": chat,
                        "disable_notification": silent,
                        "link_preview_options": { "is_disabled": true },
                    }),
                    html,
                    plain,
                );
                if let Some(topic) = topic {
                    body["message_thread_id"] = json!(topic);
                }
                if let Some(reply) = reply_to {
                    // Sent anyway when the message it answers is gone.
                    body["reply_parameters"] =
                        json!({ "message_id": reply, "allow_sending_without_reply": true });
                }
                if !buttons.is_empty() {
                    body["reply_markup"] = markup(buttons);
                }
                let value = self.request("sendMessage", &body, CALL_MAX_SECS)?;
                let id = value.get("message_id").and_then(Value::as_i64);
                id.map(Outcome::Message).ok_or_else(|| Failure::Bad("sendMessage gave no message".into()))
            }
            Call::CreateTopic { name, icon } => {
                let mut body = json!({ "chat_id": chat, "name": name });
                self.set_icon(&mut body, *icon);
                let value = self.request("createForumTopic", &body, CALL_MAX_SECS)?;
                let topic = value.get("message_thread_id").and_then(Value::as_i64);
                topic.map(Outcome::Topic).ok_or_else(|| Failure::Bad("createForumTopic gave no topic".into()))
            }
            Call::EditTopic { topic, name, icon } => {
                let mut body = json!({ "chat_id": chat, "message_thread_id": topic, "name": name });
                // Without an icon to show, the current one is kept.
                self.set_icon(&mut body, *icon);
                self.request("editForumTopic", &body, CALL_MAX_SECS).map(|_| Outcome::Ok)
            }
            Call::Edit { message, html, buttons } => {
                let body = with_text(
                    json!({
                        "chat_id": chat,
                        "message_id": message,
                        "link_preview_options": { "is_disabled": true },
                        // Always sent: an empty list takes the old buttons away.
                        "reply_markup": markup(buttons),
                    }),
                    html,
                    plain,
                );
                self.request("editMessageText", &body, CALL_MAX_SECS).map(|_| Outcome::Ok)
            }
            Call::Document { topic, name, text } => {
                let value = self.send_document(chat, *topic, name, text)?;
                let id = value.get("message_id").and_then(Value::as_i64);
                id.map(Outcome::Message).ok_or_else(|| Failure::Bad("sendDocument gave no message".into()))
            }
            Call::Delete { message } => {
                let body = json!({ "chat_id": chat, "message_id": message });
                self.request("deleteMessage", &body, CALL_MAX_SECS).map(|_| Outcome::Ok)
            }
            Call::Pin { message } => {
                // Silent: pinning is not news.
                let body = json!({ "chat_id": chat, "message_id": message, "disable_notification": true });
                self.request("pinChatMessage", &body, CALL_MAX_SECS).map(|_| Outcome::Ok)
            }
            Call::AnswerButton { query, text, alert } => {
                let mut body = json!({ "callback_query_id": query, "show_alert": alert });
                if let Some(text) = text {
                    body["text"] = json!(text);
                }
                self.request("answerCallbackQuery", &body, CALL_MAX_SECS).map(|_| Outcome::Ok)
            }
        }
    }

    /// Curl reads the file by itself, so it is in one that only this user can
    /// read, and that is gone when this returns.
    fn send_document(&self, chat: i64, topic: Option<i64>, name: &str, text: &str) -> Result<Value, Failure> {
        let unsent = |_| Failure::Network { before_send: true, reason: "no temporary file".into() };
        let mut file = tempfile::NamedTempFile::new().map_err(unsent)?;
        file.write_all(text.as_bytes()).and_then(|()| file.flush()).map_err(unsent)?;
        let mut body = vec![
            format!("form-string = {}", quote(&format!("chat_id={chat}"))),
            format!("form-string = {}", quote("disable_notification=true")),
            // Without it curl waits for a permission to send what is big.
            format!("header = {}", quote("Expect:")),
        ];
        if let Some(topic) = topic {
            body.push(format!("form-string = {}", quote(&format!("message_thread_id={topic}"))));
        }
        // In `form` the values are quoted once more, by the rules of curl.
        let path = file.path().to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        let form = format!("document=@\"{path}\";filename=\"{}\";type=text/plain", file_name(name));
        body.push(format!("form = {}", quote(&form)));
        self.ask("sendDocument", &body, UPLOAD_MAX_SECS)
    }

    /// Sets the custom emoji of the icon, if Telegram offers one for it.
    fn set_icon(&self, body: &mut Value, icon: Icon) {
        if let Some(id) = self.icon_id(icon) {
            body["icon_custom_emoji_id"] = json!(id);
        }
    }

    /// The custom emoji for an icon: the first of its emojis that Telegram
    /// offers. None if there is none, or the list could not be had now.
    fn icon_id(&self, icon: Icon) -> Option<String> {
        // Topic icons can only be custom emoji: the emojis are our choice of
        // what each state looks like, with fallbacks for when one is missing.
        let wanted: &[&str] = match icon {
            Icon::Active => &["🔥", "⚡", "🚀"],
            Icon::Quiet => &["💤", "☕", "✅", "📁"],
            Icon::Inbox => &["📥", "🔔", "❗", "📣"],
        };
        let table = self.icons()?;
        wanted
            .iter()
            .find_map(|emoji| table.iter().find(|(e, _)| bare(e) == *emoji).map(|(_, id)| id.clone()))
    }

    /// The topic icons of Telegram, asked once and kept. A failed ask is not
    /// kept, so the next topic asks again.
    fn icons(&self) -> Option<Vec<(String, String)>> {
        let mut cache = self.inner.icons.lock().ok()?;
        if cache.is_none() {
            let value = self.request("getForumTopicIconStickers", &json!({}), CALL_MAX_SECS).ok()?;
            let table = value
                .as_array()?
                .iter()
                .filter_map(|s| {
                    let emoji = s.get("emoji")?.as_str()?;
                    let id = s.get("custom_emoji_id")?.as_str()?;
                    Some((emoji.to_owned(), id.to_owned()))
                })
                .collect();
            *cache = Some(table);
        }
        cache.clone()
    }

    /// Calls one method with a JSON body.
    fn request(&self, method: &str, body: &Value, max_secs: u64) -> Result<Value, Failure> {
        let body = [
            format!("header = {}", quote("Content-Type: application/json")),
            // The body starts with `{`: curl reads a value that starts with `@` as a file.
            format!("data-binary = {}", quote(&body.to_string())),
        ];
        self.ask(method, &body, max_secs)
    }

    /// Calls one method and gives its `result`. Only a 200 with `ok` is one.
    /// `body` are the lines of the curl config that make it.
    fn ask(&self, method: &str, body: &[String], max_secs: u64) -> Result<Value, Failure> {
        let config = self.config(method, body, max_secs);
        let text = self.run(&config, max_secs)?;
        // curl prints the body, then a newline and the status (`write-out`).
        let Some((body_text, code)) = text.rsplit_once('\n') else {
            return Err(Failure::Bad("curl gave no status".into()));
        };
        let status: u16 = code.trim().parse().map_err(|_| Failure::Bad("curl gave no status".into()))?;
        let Ok(value) = serde_json::from_str::<Value>(body_text) else {
            // A proxy or an outage answers with HTML: that is a server error.
            let description = format!("no JSON in the answer of {method}");
            return Err(Failure::Telegram { status, description, retry_after: None });
        };
        if status == 200 && value.get("ok") == Some(&Value::Bool(true)) {
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
        let description = value.get("description").and_then(Value::as_str).unwrap_or("no description");
        let retry_after = value.pointer("/parameters/retry_after").and_then(Value::as_u64);
        Err(Failure::Telegram { status, description: self.redact(description), retry_after })
    }

    /// The curl config of one request. Its values are quoted with [`quote`].
    fn config(&self, method: &str, body: &[String], max_secs: u64) -> String {
        let url = format!("{}/bot{}/{method}", self.inner.base, self.inner.token);
        let local = self.inner.base.starts_with(LOCAL);
        let mut lines = vec![
            format!("url = {}", quote(&url)),
            "silent".to_owned(),
            "show-error".to_owned(),
            format!("max-time = {max_secs}"),
            format!("connect-timeout = {CONNECT_SECS}"),
            format!("user-agent = {}", quote("better-code")),
            format!("write-out = {}", quote("\n%{http_code}")),
        ];
        lines.extend_from_slice(body);
        if local {
            lines.push(format!("proto = {}", quote("=http,https")));
            // A proxy from the environment must not take the test server away.
            lines.push(format!("noproxy = {}", quote("*")));
        } else {
            lines.push(format!("proto = {}", quote("=https")));
            lines.push(format!("proto-redir = {}", quote("=https")));
            lines.push("tlsv1.2".to_owned());
        }
        lines.push(String::new());
        lines.join("\n")
    }

    /// Runs curl with `config` on its stdin and gives what it printed. The
    /// child is killed as soon as the client stops.
    fn run(&self, config: &str, max_secs: u64) -> Result<String, Failure> {
        let mut child = Command::new(CURL)
            // `-q` first: the user's curlrc is not read.
            .args(["-q", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| Failure::Network { before_send: true, reason: "curl could not start".into() })?;
        // curl reads the whole config before it does any I/O, so this does not wait for it.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(config.as_bytes());
        }
        let out = drain(child.stdout.take());
        let err = drain(child.stderr.take());
        let started = Instant::now();
        let status = loop {
            if self.stopped() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Stopped);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Failure::Network {
                        before_send: false,
                        reason: "curl could not be waited for".into(),
                    });
                }
            }
            // curl stops by itself at max-time; this only guards a stuck one.
            if started.elapsed() > Duration::from_secs(max_secs + 10) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Network { before_send: false, reason: "curl did not stop".into() });
            }
            thread::sleep(CHECK_EVERY);
        };
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        let code = status.code();
        if code != Some(0) {
            let text = String::from_utf8_lossy(&stderr);
            let first = text.lines().next().unwrap_or("").trim();
            let reason = match code {
                Some(code) => format!("curl exit {code}: {}", self.redact(first)),
                None => "curl was stopped by a signal".to_owned(),
            };
            // 5, 6, 7: no proxy, no host, no connection. 35, 60: the TLS
            // handshake failed. In all of them the request was never sent.
            let before_send = matches!(code, Some(5 | 6 | 7 | 35 | 60));
            return Err(Failure::Network { before_send, reason });
        }
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    /// Waits `for_how_long` unless the client is stopped first.
    pub fn sleep(&self, for_how_long: Duration) -> Result<(), Failure> {
        let until = Instant::now() + for_how_long;
        while Instant::now() < until {
            if self.stopped() {
                return Err(Failure::Stopped);
            }
            thread::sleep(CHECK_EVERY);
        }
        Ok(())
    }

    /// Takes the token out of a text that may have it.
    fn redact(&self, text: &str) -> String {
        if self.inner.token.is_empty() {
            return text.to_owned();
        }
        text.replace(&self.inner.token, "<token>")
    }
}

/// Reads a pipe to its end, on a thread of its own.
/// Far more than 100 updates of Telegram can take. Whoever answers must not
/// be able to fill the memory of the core.
const MAX_ANSWER: u64 = 16 * 1024 * 1024;

fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            // Past the limit the pipe closes, and curl ends with an error.
            let _ = pipe.take(MAX_ANSWER).read_to_end(&mut bytes);
        }
        bytes
    })
}

/// A double-quoted curl config string. Curl reads only these escapes. Other
/// control characters are not in what we send (JSON escapes them), so they
/// become spaces rather than break the config.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The name of a file for the user: only what no program reads in another way.
fn file_name(name: &str) -> String {
    let safe = |c: char| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' };
    name.chars().map(safe).take(100).collect()
}

/// What a failure says, for the user and the log. Already redacted.
pub(crate) fn describe(failure: &Failure) -> String {
    match failure {
        Failure::Stopped => "stopped".to_owned(),
        Failure::Network { reason, .. } => reason.clone(),
        Failure::Telegram { status, description, .. } => format!("Telegram answered {status}: {description}"),
        Failure::Bad(text) => text.clone(),
    }
}

/// Whether a retry cannot send a message twice.
fn is_repeatable(call: &Call) -> bool {
    !matches!(call, Call::Send { .. } | Call::Document { .. } | Call::CreateTopic { .. })
}

fn is_not_modified(description: &str) -> bool {
    description.to_lowercase().contains("message is not modified")
}

/// The message, the topic or the chat is not there any more.
fn is_gone(description: &str) -> bool {
    let description = description.to_lowercase();
    ["not found", "topic_deleted", "topic_id_invalid"].iter().any(|what| description.contains(what))
}

/// An emoji without the mark that only says that it is one: Telegram writes
/// some with it.
fn bare(emoji: &str) -> &str {
    emoji.trim_end_matches('\u{fe0f}')
}

/// Puts the text of a message into `body`, as HTML or, if `plain`, as text.
fn with_text(mut body: Value, html: &str, plain: bool) -> Value {
    if plain {
        body["text"] = json!(plain_text(html));
    } else {
        body["text"] = json!(html);
        body["parse_mode"] = json!("HTML");
    }
    body
}

/// The text of some HTML: tags go, and the entities are decoded. Unknown
/// entities and a lone `<` or `&` stay as they are.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find(['<', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with('<') {
            match rest.find('>') {
                Some(end) => rest = &rest[end + 1..],
                None => {
                    out.push('<');
                    rest = &rest[1..];
                }
            }
        } else {
            match decode_entity(rest) {
                Some((c, len)) => {
                    out.push(c);
                    rest = &rest[len..];
                }
                None => {
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character of an entity that starts `text`, and how long it is.
fn decode_entity(text: &str) -> Option<(char, usize)> {
    let end = text.find(';').filter(|&end| end <= 10)?;
    let name = &text[1..end];
    let c = match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            };
            char::from_u32(code)?
        }
    };
    Some((c, end + 1))
}

fn markup(buttons: &Buttons) -> Value {
    let rows: Vec<Vec<Value>> = buttons.iter().map(|row| row.iter().map(button).collect()).collect();
    json!({ "inline_keyboard": rows })
}

fn button(button: &Button) -> Value {
    let mut value = match &button.does {
        Press::Data(data) => json!({ "text": button.text, "callback_data": data }),
        Press::Open(url) => json!({ "text": button.text, "url": url }),
    };
    let style = match button.look {
        Look::Plain => None,
        Look::Good => Some("success"),
        Look::Bad => Some("danger"),
    };
    if let Some(style) = style {
        value["style"] = json!(style);
    }
    value
}

/// The updates of a `getUpdates` answer. The offset after them is one more
/// than the highest id, including the ones that are not understood.
pub fn parse_updates(result: &Value) -> Option<(Vec<Incoming>, Option<i64>)> {
    let updates = result.as_array()?;
    let mut next = None;
    let mut items = Vec::new();
    for update in updates {
        let Some(id) = update.get("update_id").and_then(Value::as_i64) else {
            continue;
        };
        let after = id.saturating_add(1);
        next = Some(next.map_or(after, |n: i64| n.max(after)));
        items.extend(parse_update(update));
    }
    Some((items, next))
}

/// One update, if it is a message or a button press that the bot can use.
pub fn parse_update(update: &Value) -> Option<Incoming> {
    if let Some(message) = update.get("message") {
        return parse_message(message);
    }
    update.get("callback_query").and_then(parse_button)
}

fn parse_message(message: &Value) -> Option<Incoming> {
    let from = who(message.get("from")?, message.get("chat")?)?;
    let id = message.get("message_id")?.as_i64()?;
    let topic = message.get("message_thread_id").and_then(Value::as_i64);
    let reply_to = reply_target(message, topic);
    // Telegram gives seconds; the bot works in milliseconds.
    let at = message.get("date")?.as_i64()?.checked_mul(1000)?;
    let text = message.get("text").and_then(Value::as_str).map(str::to_owned);
    Some(Incoming::Message { from, id, topic, reply_to, at, text })
}

/// What a message answers. In a topic, the first message has a reply to the
/// service message that opened the topic: that one is not a reply.
fn reply_target(message: &Value, topic: Option<i64>) -> Option<i64> {
    let target = message.get("reply_to_message")?;
    if target.get("forum_topic_created").is_some() {
        return None;
    }
    let id = target.get("message_id").and_then(Value::as_i64)?;
    if topic == Some(id) {
        return None;
    }
    Some(id)
}

fn parse_button(query: &Value) -> Option<Incoming> {
    let id = query.get("id")?.as_str()?.to_owned();
    // Buttons of other messages (a game, an inline message) have no data
    // and no message of this chat: they are not ours.
    let data = query.get("data")?.as_str()?.to_owned();
    let message = query.get("message")?;
    let from = who(query.get("from")?, message.get("chat")?)?;
    let message = message.get("message_id").and_then(Value::as_i64);
    Some(Incoming::Button { from, query: id, message, data })
}

/// Who writes, in which chat. The private chat with the bot is the user's.
fn who(from: &Value, chat: &Value) -> Option<Who> {
    let id = from.get("id")?.as_i64()?;
    let chat_id = chat.get("id")?.as_i64()?;
    let private = chat.get("type").and_then(Value::as_str) == Some("private");
    let first = from.get("first_name").and_then(Value::as_str).unwrap_or("");
    let last = from.get("last_name").and_then(Value::as_str).unwrap_or("");
    let full = format!("{first} {last}").trim().to_owned();
    let name = if full.is_empty() {
        from.get("username").and_then(Value::as_str).map_or_else(|| id.to_string(), str::to_owned)
    } else {
        full
    };
    Some(Who { id, name, chat: chat_id, private })
}
