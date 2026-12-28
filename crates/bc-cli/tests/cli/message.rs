use bc_proto::{AgentMessage, MessageKind, Reply, Request, now};
use serde_json::json;

use crate::fake::{Core, bc, run_with_input, stderr, stdout};

fn message(text: &str, read: bool) -> AgentMessage {
    AgentMessage {
        id: 7,
        agent: "a1b2".into(),
        session: "k3f9".into(),
        to_agent: true,
        kind: MessageKind::Text,
        text: text.into(),
        at: now(),
        read,
    }
}

#[test]
fn a_session_writes_to_an_agent() {
    let core = Core::new();
    let mut command = bc(core.home.path(), &["message", "send", "a1b2", "only", "the api"]);
    let output = command.env("BC_SESSION", "k3f9").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let command = bc(core.home.path(), &["message", "send", "a1b2", "-"]);
    assert!(run_with_input(command, b"from the input\n").status.success());
    let sent: Vec<_> = core.requests().into_iter().filter(|r| r["op"] == "send_message").collect();
    assert_eq!((&sent[0]["to"], &sent[0]["text"]), (&json!("a1b2"), &json!("only the api")));
    assert_eq!(sent[0]["origin"]["session"], "k3f9");
    assert_eq!(sent[1]["text"], "from the input");
}

#[test]
fn an_agent_waits_for_the_reply() {
    let core = Core::answering(|request| match request {
        Request::Messages { unread: true, waits: true, .. } => {
            Some(Reply::Messages(vec![message("orders", false)]))
        }
        _ => None,
    });
    let args = ["message", "send", "parent", "--wait", "Which one?"];
    let output = bc(core.home.path(), &args).env("BC_AGENT_ID", "a1b2").output().unwrap();
    assert_eq!((output.status.code(), stdout(&output)), (Some(0), "orders\n"), "{}", stderr(&output));
    assert_eq!(core.requests()[0]["to"], "parent");
}

#[test]
fn a_reply_that_does_not_come_is_code_3() {
    let core = Core::new();
    let args = ["message", "wait", "--timeout", "1s"];
    let output = bc(core.home.path(), &args).env("BC_AGENT_ID", "a1b2").output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(stdout(&output).contains("bcode message wait"));
}

#[test]
fn wrong_messages_are_not_sent() {
    let core = Core::new();
    assert!(core.error(&["message", "send", "a1b2", " "]).contains("empty"));
    assert!(core.error(&["message", "send", "a1b2", "x", "--wait"]).contains("only an agent"));
    assert!(core.error(&["message", "wait"]).contains("only an agent"));
    assert!(core.requests().iter().all(|r| r["op"] != "send_message"));
}

#[test]
fn lists_what_was_received() {
    let core = Core::answering(|request| match request {
        Request::Messages { unread: false, .. } => {
            Some(Reply::Messages(vec![message("first\nsecond", true), message("third", false)]))
        }
        _ => None,
    });
    let listed = core.ok(&["message", "ls"]);
    for text in ["m7", "parent", "read", "new", "first", "second", "third"] {
        assert!(listed.contains(text), "{listed}");
    }
    assert_eq!(Core::new().ok(&["message", "ls"]), "no messages\n");
}
