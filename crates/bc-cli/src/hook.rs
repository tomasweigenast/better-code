//! `bcode hook`: tells the core what Claude Code is doing.
//!
//! Claude waits for this and a failure would show up in the session, so
//! whatever goes wrong the answer is silence.

use std::io::{self, Read};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use bc_client::Client;
use bc_proto::{Reply, Request};
use serde_json::{Map, Value};

use crate::output::print;

/// For what runs on every tool call and refresh.
pub const FAST: Duration = Duration::from_millis(300);
/// For what runs on every tool call too, and may bring a message that the core
/// does not repeat.
const MAIL: Duration = Duration::from_secs(1);
/// For events that happen once per turn, whose output Claude may use.
const SLOW: Duration = Duration::from_secs(5);

/// The tools that the core may refuse. `Task` is the old name of `Agent`.
const GUARDED: [&str; 9] =
    ["Agent", "Bash", "Edit", "MultiEdit", "NotebookEdit", "Read", "Task", "Workflow", "Write"];

/// More than any payload that matters.
const MAX_PAYLOAD: u64 = 16 << 20;

/// What the core needs of a tool that finished. Its response can be huge.
const RESULT_FIELDS: [&str; 7] =
    ["hook_event_name", "session_id", "transcript_path", "cwd", "tool_name", "tool_use_id", "tool_input"];

pub fn run(event: String) {
    let started = Instant::now();
    let on_tool = matches!(event.as_str(), "PreToolUse" | "PostToolUse" | "PermissionRequest");
    let Some(request) = within(if on_tool { FAST } else { SLOW }, || prepare(event)).flatten() else {
        return;
    };
    let left = |limit: Duration| limit.saturating_sub(started.elapsed());
    let output = match limit(&request) {
        Some(limit) => within(left(limit), || ask(Client::connect().ok()?, request)).flatten(),
        None => {
            within(left(FAST), || Client::connect().ok()).flatten().and_then(|client| ask(client, request))
        }
    };
    if let Some(output) = output {
        let _ = print(&format!("{output}\n"));
    }
}

/// How long all of it can take, if there is a limit.
fn limit(request: &Request) -> Option<Duration> {
    let (Request::Hook { event, payload, .. } | Request::AgentHook { event, payload, .. }) = request else {
        return Some(FAST);
    };
    match event.as_str() {
        // The core answers when the user does, here or in the terminal, and
        // meanwhile Claude shows its dialog: no limit once it is asked.
        "PermissionRequest" => None,
        // The question would be seen only in the terminal, where the user may
        // not be, if the answer of the core came late.
        "PreToolUse" if payload["tool_name"] == "AskUserQuestion" => Some(SLOW),
        // What is not allowed would be done before the answer came.
        "PreToolUse" if payload["tool_name"].as_str().is_some_and(|tool| GUARDED.contains(&tool)) => {
            Some(SLOW)
        }
        "PreToolUse" => Some(FAST),
        "PostToolUse" => Some(MAIL),
        _ => Some(SLOW),
    }
}

/// Runs `work` and gives up on it after `limit`, wherever it is stuck.
fn within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = channel();
    thread::spawn(move || tx.send(work()));
    rx.recv_timeout(limit).ok()
}

fn prepare(event: String) -> Option<Request> {
    // Read even if it is not needed: Claude would get an error writing it.
    let payload = read_payload();
    let (session, agent) = (variable("BC_SESSION"), variable("BC_AGENT_ID"));
    if session.is_none() && agent.is_none() {
        return None;
    }
    let mut payload = serde_json::from_slice(&payload).ok()?;
    if event == "PostToolUse" {
        payload = Value::Object(small_fields(payload)?);
    }
    match (agent, session) {
        (Some(agent), _) => Some(Request::AgentHook { agent, event, payload }),
        (None, session) => Some(Request::Hook { session: session?, run: run_id(), event, payload }),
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
    variable("BC_SESSION")
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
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
    fn only_what_matters_is_waited_for() {
        let limit = |event: &str, tool: &str| {
            let payload = json!({"tool_name": tool});
            limit(&Request::Hook { session: "a".into(), run: None, event: event.into(), payload })
        };
        assert_eq!(limit("PreToolUse", "AskUserQuestion"), Some(SLOW));
        for tool in ["Agent", "Bash", "Edit", "Read", "Task", "Workflow", "Write"] {
            assert_eq!(limit("PreToolUse", tool), Some(SLOW), "{tool}");
            assert_eq!(limit("PostToolUse", tool), Some(MAIL), "{tool}");
        }
        assert_eq!(limit("PreToolUse", "Grep"), Some(FAST));
        assert_eq!(limit("PostToolUse", "AskUserQuestion"), Some(MAIL));
        assert_eq!(limit("Stop", ""), Some(SLOW));
        assert_eq!(limit("PermissionRequest", "Bash"), None);
    }

    #[test]
    fn gives_up_on_time() {
        assert_eq!(within(SLOW, || 1), Some(1));
        assert_eq!(within(Duration::from_millis(1), || thread::sleep(SLOW)), None);
        assert_eq!(within(SLOW, || -> u8 { std::panic::resume_unwind(Box::new(())) }), None);
    }
}
