//! A fake of the Telegram Bot API for the tests.
//!
//! A tiny HTTP/1.1 server on 127.0.0.1, with std only. It records every
//! request, answers from a script when one is waiting for the method and,
//! otherwise, the way Telegram answers the usual calls. A test pushes updates
//! into it, makes it fail on purpose and reads what it was asked.
//!
//! This file is self-contained (std and serde_json) so that the tests of
//! bc-core can include it with `#[path]`. Each test crate uses only part of
//! it, hence the `dead_code` allowance.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// One request, as the fake got it. A body that is not JSON is its text.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub body: Value,
    pub at: Instant,
}

/// What a request is answered with.
#[derive(Clone, Debug)]
pub enum Reply {
    /// The HTTP status, and the JSON body.
    Json(u16, Value),
    /// The connection is closed with no answer: the network is lost.
    Drop,
}

impl Reply {
    /// Telegram's error for a call.
    pub fn error(status: u16, description: &str) -> Reply {
        Reply::Json(status, json!({ "ok": false, "error_code": status, "description": description }))
    }

    /// Flood control: the call is not done, try again in `retry_after` seconds.
    pub fn flood(retry_after: u64) -> Reply {
        let description = "Too Many Requests: retry after";
        let parameters = json!({ "retry_after": retry_after });
        Reply::Json(
            429,
            json!({ "ok": false, "error_code": 429, "description": description, "parameters": parameters }),
        )
    }

    pub fn ok(result: Value) -> Reply {
        Reply::Json(200, json!({ "ok": true, "result": result }))
    }
}

#[derive(Default)]
struct State {
    requests: Vec<Request>,
    /// Answers for the next calls of a method, first first.
    script: HashMap<String, VecDeque<Reply>>,
    /// Updates for `getUpdates`, kept until an offset confirms them.
    updates: VecDeque<Value>,
    /// Every request is dropped unanswered and not recorded.
    down: bool,
    /// How long a `getUpdates` is held when nothing is waiting, at most.
    poll_hold: Duration,
    /// The result of `getMe`, if not the default.
    me: Option<Value>,
    next_id: i64,
    /// Set when the fake is dropped: the server stops, the holds end.
    stop: bool,
}

/// The fake server. Dropping it stops it.
pub struct Fake {
    base: String,
    token: String,
    state: Arc<Mutex<State>>,
}

impl Fake {
    /// Starts a server that accepts only the calls of `token`.
    pub fn start(token: &str) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").expect("the fake binds 127.0.0.1");
        listener.set_nonblocking(true).expect("the fake can poll for connections");
        let addr = listener.local_addr().expect("the fake has an address");
        let state = State { poll_hold: Duration::from_millis(300), next_id: 1000, ..State::default() };
        let state = Arc::new(Mutex::new(state));
        let fake = Fake { base: format!("http://{addr}"), token: token.to_owned(), state: state.clone() };
        let token = token.to_owned();
        thread::spawn(move || accept(listener, state, token));
        fake
    }

    /// `http://127.0.0.1:port`, to be the API base of a client.
    pub fn url(&self) -> String {
        self.base.clone()
    }

    pub fn token(&self) -> String {
        self.token.clone()
    }

    /// Every request recorded so far, in order.
    pub fn requests(&self) -> Vec<Request> {
        self.lock().requests.clone()
    }

    /// The requests of one method, in order.
    pub fn calls(&self, method: &str) -> Vec<Request> {
        self.requests().into_iter().filter(|r| r.method == method).collect()
    }

    pub fn count(&self, method: &str) -> usize {
        self.calls(method).len()
    }

    /// Waits until `method` was asked `n` times, at most `timeout`.
    pub fn wait_for(&self, method: &str, n: usize, timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        while Instant::now() < until {
            if self.count(method) >= n {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.count(method) >= n
    }

    /// Makes the next call of `method` get `reply`, instead of the usual answer.
    pub fn script(&self, method: &str, reply: Reply) {
        self.lock().script.entry(method.to_owned()).or_default().push_back(reply);
    }

    /// Adds an update for `getUpdates`.
    pub fn push_update(&self, update: Value) {
        self.lock().updates.push_back(update);
    }

    /// While down, every request is dropped, as if the network was gone.
    pub fn set_down(&self, down: bool) {
        self.lock().down = down;
    }

    /// How long a `getUpdates` with nothing waiting is held, at most.
    pub fn set_poll_hold(&self, hold: Duration) {
        self.lock().poll_hold = hold;
    }

    /// The result of `getMe`.
    pub fn set_me(&self, result: Value) {
        self.lock().me = Some(result);
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("the fake state is not poisoned")
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.lock().stop = true;
    }
}

/// A private text message from `user` (the chat is the user's id), as Telegram sends it.
pub fn text_update(update_id: i64, message_id: i64, text: &str) -> Value {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": message_id,
            "date": 1_700_000_000,
            "from": { "id": 42, "is_bot": false, "first_name": "Tomas", "username": "tomas" },
            "chat": { "id": 42, "type": "private", "first_name": "Tomas" },
            "text": text,
        },
    })
}

/// A private message in a topic: `reply_to` is the message it answers, if any.
pub fn topic_update(
    update_id: i64,
    message_id: i64,
    topic: i64,
    reply_to: Option<Value>,
    text: &str,
) -> Value {
    let mut message = json!({
        "message_id": message_id,
        "message_thread_id": topic,
        "is_topic_message": true,
        "date": 1_700_000_000,
        "from": { "id": 42, "is_bot": false, "first_name": "Tomas" },
        "chat": { "id": 42, "type": "private", "first_name": "Tomas" },
        "text": text,
    });
    if let Some(reply_to) = reply_to {
        message["reply_to_message"] = reply_to;
    }
    json!({ "update_id": update_id, "message": message })
}

/// A button press on the message `message_id` of the private chat.
pub fn button_update(update_id: i64, query: &str, message_id: i64, data: &str) -> Value {
    json!({
        "update_id": update_id,
        "callback_query": {
            "id": query,
            "from": { "id": 42, "is_bot": false, "first_name": "Tomas" },
            "message": {
                "message_id": message_id,
                "date": 1_700_000_000,
                "chat": { "id": 42, "type": "private", "first_name": "Tomas" },
                "text": "buttons",
            },
            "chat_instance": "1",
            "data": data,
        },
    })
}

fn accept(listener: TcpListener, state: Arc<Mutex<State>>, token: String) {
    loop {
        if state.lock().expect("the fake state is not poisoned").stop {
            return;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let (state, token) = (state.clone(), token.clone());
                thread::spawn(move || serve(stream, &state, &token));
            }
            Err(_) => thread::sleep(Duration::from_millis(2)),
        }
    }
}

fn serve(mut stream: TcpStream, state: &Mutex<State>, token: &str) {
    // Accepted sockets may inherit the non-blocking mode of the listener.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let Some((path, body)) = read_request(&stream) else { return };
    let method = path.rsplit('/').next().unwrap_or("").to_owned();
    let body: Value = serde_json::from_slice(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
    let scripted = {
        let mut st = state.lock().expect("the fake state is not poisoned");
        if st.down {
            return;
        }
        st.requests.push(Request { method: method.clone(), body: body.clone(), at: Instant::now() });
        st.script.get_mut(&method).and_then(VecDeque::pop_front)
    };
    let reply = if path.starts_with(&format!("/bot{token}/")) {
        scripted.unwrap_or_else(|| answer(state, &method, &body))
    } else {
        Reply::error(401, "Unauthorized")
    };
    respond(&mut stream, reply);
}

/// The path and the body of one request. None if it is not a request.
fn read_request(stream: &TcpStream) -> Option<(String, Vec<u8>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let path = line.split_whitespace().nth(1)?.to_owned();
    let mut length = 0;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        match header.split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().ok()?;
            }
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((path, body))
}

/// The usual answer of a method, as Telegram gives it.
fn answer(state: &Mutex<State>, method: &str, body: &Value) -> Reply {
    match method {
        "getUpdates" => poll(state, body),
        "getMe" => {
            let me = state.lock().expect("the fake state is not poisoned").me.clone();
            let default = json!({
                "id": 7,
                "is_bot": true,
                "first_name": "better-code test",
                "username": "bcode_test_bot",
                "has_topics_enabled": true,
            });
            Reply::ok(me.unwrap_or(default))
        }
        "sendDocument" => {
            let mut st = state.lock().expect("the fake state is not poisoned");
            st.next_id += 1;
            Reply::ok(json!({ "message_id": st.next_id }))
        }
        "sendMessage" => {
            let mut st = state.lock().expect("the fake state is not poisoned");
            st.next_id += 1;
            let message_id = st.next_id;
            let chat = body.get("chat_id").cloned().unwrap_or(Value::Null);
            let text = body.get("text").cloned().unwrap_or(Value::Null);
            Reply::ok(
                json!({ "message_id": message_id, "date": 1_700_000_000, "chat": { "id": chat }, "text": text }),
            )
        }
        "createForumTopic" => {
            let mut st = state.lock().expect("the fake state is not poisoned");
            st.next_id += 1;
            let thread = st.next_id;
            let name = body.get("name").cloned().unwrap_or(Value::Null);
            Reply::ok(json!({ "message_thread_id": thread, "name": name }))
        }
        "getForumTopicIconStickers" => Reply::ok(json!([
            { "emoji": "🔥", "custom_emoji_id": "icon-fire" },
            { "emoji": "💤", "custom_emoji_id": "icon-sleep" },
            { "emoji": "📥", "custom_emoji_id": "icon-inbox" },
            { "emoji": "🎯", "custom_emoji_id": "icon-target" },
        ])),
        _ => Reply::ok(json!(true)),
    }
}

/// `getUpdates`: the updates from the offset on, or nothing once the hold
/// is over. The hold is what the caller asked, at most `poll_hold`.
fn poll(state: &Mutex<State>, body: &Value) -> Reply {
    let offset = body.get("offset").and_then(Value::as_i64).unwrap_or(0);
    let asked = Duration::from_secs(body.get("timeout").and_then(Value::as_u64).unwrap_or(0));
    let hold = asked.min(state.lock().expect("the fake state is not poisoned").poll_hold);
    let until = Instant::now() + hold;
    loop {
        {
            let mut st = state.lock().expect("the fake state is not poisoned");
            if st.stop {
                break;
            }
            // Updates before the offset are confirmed: Telegram forgets them.
            st.updates.retain(|u| u.get("update_id").and_then(Value::as_i64).unwrap_or(0) >= offset);
            if !st.updates.is_empty() {
                let batch: Vec<Value> = st.updates.iter().take(100).cloned().collect();
                return Reply::ok(Value::Array(batch));
            }
        }
        if Instant::now() >= until {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Reply::ok(json!([]))
}

fn respond(stream: &mut TcpStream, reply: Reply) {
    match reply {
        Reply::Drop => {}
        Reply::Json(status, value) => {
            let text = value.to_string();
            let head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason(status),
                text.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(text.as_bytes());
            let _ = stream.flush();
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Error",
    }
}
