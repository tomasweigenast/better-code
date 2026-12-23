//! `bc hook`: tells the core what Claude Code is doing.
//!
//! Claude waits for this and a failure would show up in the session, so
//! whatever goes wrong the answer is silence.

use std::io::{self, Read};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use bc_client::Client;
use bc_proto::{Reply, Request};
use serde_json::{Map, Value, json};

use crate::output::print;

/// For what runs on every tool call and refresh.
pub const FAST: Duration = Duration::from_millis(300);
/// For events that happen once per turn, whose output Claude may use.
const SLOW: Duration = Duration::from_secs(5);

/// More than any payload that matters.
const MAX_PAYLOAD: u64 = 16 << 20;

/// What the core needs of a tool that finished. Its response can be huge.
const RESULT_FIELDS: [&str; 7] =
    ["hook_event_name", "session_id", "transcript_path", "cwd", "tool_name", "tool_use_id", "tool_input"];

/// The answer to Claude's own question tool: its questions are only seen in
/// the terminal, where the user may not be.
const DENY_QUESTION: &str = "In this session the user may not be looking at the terminal. \
Ask the same thing with `bc ask`, from Bash with a timeout of 600000 ms: \
bc ask \"<question>\" -o \"<option>\" -o \"<option>\" --recommended <n>. \
It waits for the answer and prints it. If it exits with code 3, its output says how to go on waiting. \
See the skill better-code:bc.";

/// What to do with an event.
enum Next {
    /// The answer is known without the core.
    Say(Value),
    Tell(Client, Box<Request>),
}

pub fn run(event: String) {
    let output = if event == "PermissionRequest" {
        // The core answers when the user does, here or in the terminal, and
        // meanwhile Claude shows its dialog: no limit once it is asked.
        within(FAST, || prepare(event)).flatten().and_then(follow)
    } else {
        let limit = if matches!(event.as_str(), "PreToolUse" | "PostToolUse") { FAST } else { SLOW };
        within(limit, || prepare(event).and_then(follow)).flatten()
    };
    if let Some(output) = output {
        let _ = print(&format!("{output}\n"));
    }
}

/// Runs `work` and gives up on it after `limit`, wherever it is stuck.
fn within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = channel();
    thread::spawn(move || tx.send(work()));
    rx.recv_timeout(limit).ok()
}

fn prepare(event: String) -> Option<Next> {
    // Read even if it is not needed: Claude would get an error writing it.
    let payload = read_payload();
    let session = session()?;
    let mut payload = serde_json::from_slice(&payload).ok()?;
    if let Some(answer) = deny(&event, &payload) {
        return Some(Next::Say(answer));
    }
    if event == "PostToolUse" {
        payload = Value::Object(small_fields(payload)?);
    }
    let request = Request::Hook { session, run: run_id(), event, payload };
    Some(Next::Tell(Client::connect().ok()?, request.into()))
}

fn deny(event: &str, payload: &Value) -> Option<Value> {
    let question = event == "PreToolUse" && payload["tool_name"] == "AskUserQuestion";
    question.then(|| {
        json!({"hookSpecificOutput": {
            "hookEventName": event,
            "permissionDecision": "deny",
            "permissionDecisionReason": DENY_QUESTION,
        }})
    })
}

fn follow(next: Next) -> Option<Value> {
    match next {
        Next::Say(answer) => Some(answer),
        Next::Tell(client, request) => ask(client, *request),
    }
}

fn ask(mut client: Client, request: Request) -> Option<Value> {
    match client.request(&request).ok()? {
        Reply::Hook(output) => output.stdout,
        _ => None,
    }
}

fn small_fields(payload: Value) -> Option<Map<String, Value>> {
    let Value::Object(mut fields) = payload else { return None };
    fields.retain(|key, _| RESULT_FIELDS.contains(&key.as_str()));
    Some(fields)
}

/// The session this runs in, if it is one of ours.
pub fn session() -> Option<String> {
    std::env::var("BC_SESSION").ok().filter(|id| !id.is_empty())
}

/// The process of the session that this runs in.
pub fn run_id() -> Option<u64> {
    std::env::var("BC_RUN").ok()?.parse().ok()
}

/// The standard input; empty if it is too big or can't be read.
pub fn read_payload() -> Vec<u8> {
    let mut input = io::stdin().lock();
    let mut payload = Vec::new();
    let read = input.by_ref().take(MAX_PAYLOAD + 1).read_to_end(&mut payload);
    if read.is_err() || payload.len() as u64 > MAX_PAYLOAD {
        payload.clear();
        let _ = io::copy(&mut input, &mut io::sink());
    }
    payload
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_tool_result_is_reported_without_its_response() {
        let payload = json!({
            "tool_name": "Bash", "tool_use_id": "t1", "cwd": "/a",
            "tool_input": {"command": "x"}, "tool_response": {"stdout": "y"},
        });
        let fields = small_fields(payload).unwrap();
        let expected =
            json!({"tool_name": "Bash", "tool_use_id": "t1", "cwd": "/a", "tool_input": {"command": "x"}});
        assert_eq!(Value::Object(fields), expected);
        assert_eq!(small_fields(json!([1])), None);
    }

    #[test]
    fn claude_asks_with_bc() {
        let tool = |name: &str| json!({"tool_name": name});
        let answer = deny("PreToolUse", &tool("AskUserQuestion")).unwrap();
        assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(deny("PreToolUse", &tool("Bash")), None);
        assert_eq!(deny("Stop", &json!({})), None);
    }

    #[test]
    fn gives_up_on_time() {
        assert_eq!(within(SLOW, || 1), Some(1));
        assert_eq!(within(Duration::from_millis(1), || thread::sleep(SLOW)), None);
        assert_eq!(within(SLOW, || -> u8 { std::panic::resume_unwind(Box::new(())) }), None);
    }
}
