//! Agents that speak ACP. The scripts are the agent's side of a conversation.

use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use bc_agents::{AcpPolicy, Cancel, Event, Reason, Role, RunError};
use bc_proto::What;
use serde_json::{Value, json};

use crate::fake::{Fake, alive};

/// Functions for the scripts, and the start of every conversation.
const START: &str = r#"
expect() { # part of the next message
  read -r line || exit 8
  printf '%s\n' "$line" >> received
  case "$line" in *"$1"*) ;; *) echo "expected $1, got $line" >&2; exit 7;; esac
}
answer() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
update() { printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":%s}}\n' "${2:-s1}" "$1"; }
say() { update '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}' "$2"; }
ask() { # id, tool call, session
  printf '{"jsonrpc":"2.0","id":"%s","method":"session/request_permission","params":{"sessionId":"%s","toolCall":%s,"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}\n' "$1" "${3:-s1}" "$2"
}
expect initialize; answer 1 '{"protocolVersion":1}'
expect session/new; answer 2 '{"sessionId":"s1","configOptions":[{"id":"model"},{"id":"effort"}]}'
expect set_mode; answer 3 '{}'
"#;
const END: &str = r#"
answer 4 '{"stopReason":"end_turn"}'
read -r line
"#;

fn fake(script: &str, mut spec: Value) -> Fake {
    spec["transport"] = "acp".into();
    let mut fake = Fake::new().backend("agent", &format!("{START}{script}"), spec);
    fake.request.idle_timeout = Some(Duration::from_secs(10));
    fake
}

fn notes<'a>(entries: &'a [What]) -> Vec<&'a str> {
    let note = |what: &'a What| match what {
        What::Note { text } => Some(text.as_str()),
        _ => None,
    };
    entries.iter().filter_map(note).collect()
}

#[test]
fn a_whole_turn() {
    let script = r#"
expect provider/model; answer 4 '{"configOptions":[{"id":"effort"}]}'
expect high; answer 5 '{"configOptions":[]}'
expect BRIEF
ask p1 '{"toolCallId":"t","kind":"execute","rawInput":{"command":"go test ./...","cwd":"'"$(pwd -P)"'"}}'
expect '"optionId":"once"'
say 'Running '; say 'the tests.'; say 'not mine' other
update '{"sessionUpdate":"tool_call","toolCallId":"t","kind":"execute","title":"go test","rawInput":{"command":"go test ./..."}}'
update '{"sessionUpdate":"tool_call_update","toolCallId":"t","status":"in_progress"}'
update '{"sessionUpdate":"tool_call_update","toolCallId":"t","status":"failed","content":[{"type":"content","content":{"type":"text","text":"FAIL"}},{"type":"diff"}]}'
say 'RESULT: '; say OK
answer 6 '{"stopReason":"end_turn"}'
read -r line; echo closed > closed
"#;
    let spec = json!({
        "model": "example",
        "models": {"example": "provider/model"},
        "acp_allow_commands": ["go test ./..."],
    });
    let mut fake = fake(script, spec);
    fake.request.role = Role::find("tests").unwrap();
    fake.request.effort = Some("high".into());
    let done = fake.run();
    assert_eq!(done.text(), "Running the tests.\n\nRESULT: OK");
    assert_eq!(
        done.entries[1..],
        [
            What::Phase { text: "Waiting for agent".into() },
            What::Note {
                text: format!(
                    "Approved once (allowed for tests): go test ./... (cwd {})",
                    fake.dir.path().canonicalize().unwrap().display()
                )
            },
            What::Text { text: "Running the tests.".into() },
            What::Tool {
                id: "t".into(),
                name: "execute".into(),
                summary: "go test ./...".into(),
                input: "go test ./...".into()
            },
            What::ToolResult { id: "t".into(), output: "FAIL".into(), error: true },
            What::Text { text: "RESULT: OK".into() },
        ]
    );
    let received = fake.read("received");
    assert!(
        received.contains("Commands approved in advance") && received.contains("- go test ./..."),
        "{received}"
    );
    assert_eq!(fake.read("closed"), "closed", "it can end by itself");
}

#[test]
fn the_user_decides_while_the_agent_goes_on() {
    let script = format!(
        r#"expect BRIEF
ask p1 '{{"kind":"execute","rawInput":{{"command":"make","cwd":"/x"}}}}'
ask p2 '{{"kind":"edit","rawInput":{{"file_path":"a.go"}}}}'
say working
expect '"id":"p2"'
say more
expect '"id":"p1"'
{END}"#
    );
    let mut fake = fake(&script, json!({}));
    // Longer than the agent may be silent: it is waiting for us.
    fake.request.idle_timeout = Some(Duration::from_millis(700));
    fake.request.approve = Some(Arc::new(|action| {
        let make = action.starts_with("make");
        thread::sleep(Duration::from_millis(if make { 1400 } else { 1000 }));
        make
    }));
    let done = fake.run();
    assert_eq!(done.text(), "workingmore");
    assert_eq!(
        notes(&done.entries),
        ["Denied (by the user): edit a.go", "Approved once (by the user): make (cwd /x)"]
    );
}

#[test]
fn what_nobody_can_approve_is_denied() {
    let edit = r#"{"kind":"edit","rawInput":{"file_path":"a.go"}}"#;
    let script = format!("expect BRIEF\nask p1 '{edit}'\nexpect '\"optionId\":\"no\"'\nsay ok\n{END}");
    let denied = |fake: &Fake| {
        let done = fake.run();
        assert_eq!(done.text(), "ok");
        assert!(notes(&done.entries)[0].starts_with("Denied ("), "{}", done.transcript());
    };
    // Without anybody to ask.
    denied(&fake(&script, json!({})));
    // Strict, in the backend or in the request.
    let never = Arc::new(|_: &str| panic!("it must not ask"));
    let mut strict = fake(&script, json!({"acp_policy": "strict"}));
    strict.request.approve = Some(never.clone());
    denied(&strict);
    let mut strict = fake(&script, json!({"acp_policy": "manual"}));
    strict.request.approve = Some(never);
    strict.request.acp_policy = Some(AcpPolicy::Strict);
    denied(&strict);
    // Who should decide fails.
    let mut broken = fake(&script, json!({}));
    broken.request.approve = Some(Arc::new(|_| panic!("expected by the test")));
    denied(&broken);
    // For another session.
    let other = script.replace(&format!("'{edit}'"), &format!("'{edit}' other"));
    let mut other = fake(&other, json!({}));
    other.request.approve = Some(Arc::new(|_| true));
    denied(&other);
}

#[test]
fn a_permission_without_an_option_to_allow_once() {
    let script = format!(
        r#"expect BRIEF
echo '{{"id":7,"method":"session/request_permission","params":{{"sessionId":"s1","toolCall":{{"title":"All"}},"options":[{{"optionId":"x","kind":"allow_always"}}]}}}}'
expect '"outcome":"cancelled"'
say ok
{END}"#
    );
    let mut fake = fake(&script, json!({}));
    fake.request.approve = Some(Arc::new(|_| true));
    assert_eq!(fake.run().text(), "ok");
}

#[test]
fn other_requests_get_an_error() {
    let script = format!(
        r#"expect BRIEF
echo '{{"id":"r","method":"fs/read_text_file","params":{{}}}}'
expect -32601
echo '{{"method":"unknown/notification"}}'
echo
say ok
{END}"#
    );
    assert_eq!(fake(&script, json!({})).run().text(), "ok");
}

#[test]
fn an_effort_it_does_not_want() {
    let refuse = r#"expect effort; echo '{"id":4,"error":{"code":1,"message":"no such effort"}}'"#;
    let script = format!("{refuse}\nexpect BRIEF\nsay ok\n{}", END.replace("answer 4", "answer 5"));
    let mut fake = fake(&script, json!({}));
    // The role's is only a suggestion.
    fake.request.role = Role::find("review").unwrap();
    let done = fake.run();
    assert_eq!(done.text(), "ok");
    assert!(notes(&done.entries)[0].contains("no such effort"));
    fake.request.effort = Some("max".into());
    assert_eq!(fake.run().failure(), "agent: session/set_config_option: no such effort");
}

#[test]
fn failures() {
    for (script, message) in [
        ("expect BRIEF; echo sorry >&2; exit 3", "session/prompt: the agent ended: exit status: 3 (sorry)"),
        ("expect BRIEF; echo oops", "session/prompt: not an ACP message: oops"),
        ("expect BRIEF; answer 4 null", "session/prompt: the answer has no result"),
        ("expect BRIEF; answer 4 '{\"stopReason\":\"end_turn\"}'", "the turn finished without an answer"),
        ("expect BRIEF; say x; answer 4 '{\"stopReason\":\"refusal\"}'", "the turn stopped with \"refusal\""),
    ] {
        assert_eq!(fake(script, json!({})).run().failure(), format!("agent: {message}"));
    }
    let acp = |script| Fake::new().backend("agent", script, json!({"transport": "acp", "model": "m"})).run();
    let done = acp(r#"read -r x; echo '{"id":1,"result":{"protocolVersion":2}}'; read -r x"#);
    assert_eq!(done.failure(), "agent: unsupported ACP version 2");
    let done = acp(r#"read -r x; echo '{"id":1,"result":{"protocolVersion":1}}'
read -r x; echo '{"id":2,"result":{"sessionId":"s"}}'
read -r x; echo '{"id":3,"result":{}}'; read -r x"#);
    assert_eq!(done.failure(), "agent: the agent has no model option for \"m\"");
}

#[test]
fn usage_limits_and_stalls() {
    let done =
        fake("expect BRIEF; echo '{\"id\":4,\"error\":{\"message\":\"quota exceeded\"}}'", json!({})).run();
    assert!(matches!(done.result, Err(RunError::Unavailable { reason: Reason::UsageLimit, .. })));
    let mut silent = fake("expect BRIEF; exec sleep 60", json!({}));
    silent.request.idle_timeout = Some(Duration::from_millis(300));
    let done = silent.run();
    assert!(matches!(done.result, Err(RunError::Unavailable { reason: Reason::Stalled, .. })));
}

#[test]
fn cancelling_tells_the_agent() {
    let script = r#"expect BRIEF; echo $$ > pid; say 'half '; ask p1 '{"title":"x"}'; read -r line; echo "$line" > last"#;
    let mut fake = fake(script, json!({}));
    let (asked, wait) = channel();
    // Nobody will ever answer.
    fake.request.approve = Some(Arc::new(move |_| {
        asked.send(()).unwrap();
        thread::sleep(Duration::from_secs(60));
        true
    }));
    let cancel = Cancel::new();
    let start = Instant::now();
    let done = thread::scope(|scope| {
        let other = cancel.clone();
        scope.spawn(move || {
            wait.recv().unwrap();
            other.cancel();
        });
        fake.run_with(&cancel, |_| {})
    });
    assert_eq!(done.result, Err(RunError::Cancelled));
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(fake.read("last").contains("session/cancel"));
    assert!(done.transcript().contains("half "), "what it said is kept");
    assert!(!alive(&fake.read("pid")));
}

#[test]
fn a_long_brief_that_the_agent_does_not_read() {
    let mut fake = fake("sleep 60", json!({}));
    fake.request.brief = "x".repeat(1 << 20);
    let cancel = Cancel::new();
    let done = fake.run_with(&cancel, |event| {
        if matches!(event, Event::Entry(entry) if matches!(entry.what, What::Phase { .. })) {
            cancel.cancel();
        }
    });
    assert_eq!(done.result, Err(RunError::Cancelled));
}
