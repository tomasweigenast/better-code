use std::time::{Duration, Instant};

use bc_agents::{OnStall, Reason, RunError};
use serde_json::json;

use crate::fake::{Done, Fake, alive};

/// How long the ones that hang have. It has to be enough to start and say
/// something in a busy computer. Whoever goes on has all the time it needs.
const IDLE: Duration = Duration::from_millis(2000);

fn unavailable(done: &Done) -> (Reason, &str, &str) {
    match &done.result {
        Err(RunError::Unavailable { reason, backend, detail }) => (*reason, backend, detail),
        other => panic!("{other:?}"),
    }
}

#[test]
fn stops_a_silent_agent() {
    for mut fake in [Fake::text("echo start; exec sleep 60"), Fake::claude("exec sleep 60")] {
        fake.request.idle_timeout = Some(IDLE);
        let start = Instant::now();
        let done = fake.run();
        assert_eq!(unavailable(&done).0, Reason::Stalled);
        assert!(start.elapsed() >= IDLE && start.elapsed() < Duration::from_secs(20));
        assert!(!alive(&done.started[0].0.to_string()));
    }
}

/// A fake `claude` that runs a command which may take `timeout` ms, and then `rest`.
fn running(timeout: u64, rest: &str) -> Fake {
    let call = format!(
        r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t1","name":"Bash","input":{{"command":"make","timeout":{timeout}}}}}]}}}}"#
    );
    Fake::claude(&format!("cat >/dev/null\necho '{call}'\n{rest}"))
}

#[test]
fn a_command_that_runs_is_not_a_stall() {
    // Silent for longer than the idle time, and within what the command may take.
    let rest = r#"sleep 3; echo '{"type":"result","result":"built"}'"#;
    let mut fake = running(60_000, rest);
    fake.request.idle_timeout = Some(IDLE);
    assert_eq!(fake.run().text(), "built");
}

#[test]
fn a_command_that_hangs_is_a_stall() {
    let mut fake = running(1_000, "exec sleep 60");
    fake.request.idle_timeout = Some(IDLE);
    let start = Instant::now();
    let done = fake.run();
    let (reason, _, detail) = unavailable(&done);
    assert_eq!(reason, Reason::Stalled);
    assert!(detail.ends_with("with a tool call running"), "{detail}");
    assert!(start.elapsed() >= IDLE + Duration::from_secs(1) && start.elapsed() < Duration::from_secs(20));
}

#[test]
fn stops_an_agent_without_usage() {
    let mut fake = Fake::text(r#"echo "Claude AI usage limit reached, resets at 5pm" >&2; exec sleep 60"#);
    fake.request.idle_timeout = Some(IDLE);
    let done = fake.run();
    let detail = "Claude AI usage limit reached, resets at 5pm";
    assert_eq!(unavailable(&done), (Reason::UsageLimit, "x", detail));
    assert_eq!(done.result.unwrap_err().to_string(), format!("x: the agent hit a usage limit: {detail}"));
}

#[test]
fn ending_because_of_the_usage() {
    for script in ["echo '429 Too Many Requests' >&2; exit 1", "echo '429 Too Many Requests'; exit 1"] {
        assert_eq!(unavailable(&Fake::text(script).run()).0, Reason::UsageLimit);
    }
    let result = r#"echo '{"type":"result","result":"You'"'"'ve hit your limit","is_error":true}'"#;
    let done = Fake::claude(result).run();
    assert_eq!(unavailable(&done).1, "claude");
    // It worked: then it only talks about limits.
    assert_eq!(Fake::text("echo 429").run().text(), "429");
}

#[test]
fn an_agent_that_goes_on_only_quoted_the_limit() {
    let mut fake = Fake::text(
        "echo 'the API returns 429'; for i in 1 2 3 4 5 6 7 8 9 10 11 12; do sleep 0.2; echo working; done; echo done",
    );
    // Less than all that it takes, and much more than each silence.
    fake.request.idle_timeout = Some(IDLE);
    assert!(fake.run().text().ends_with("done"));
}

#[test]
fn silence_of_who_never_reports_means_nothing() {
    let response = json!({"format": "json", "pointer": "/response"});
    let script = r#"sleep 0.4; echo '{"response":"ok"}'"#;
    let mut fake = Fake::new().backend("x", script, json!({"response": response}));
    fake.request.idle_timeout = Some(Duration::from_millis(100));
    assert_eq!(fake.run().text(), "ok");
    // Unless its own configuration says so.
    let mut fake = Fake::new().backend("x", script, json!({"response": response, "idle_timeout": "100ms"}));
    fake.request.idle_timeout = None;
    assert_eq!(unavailable(&fake.run()).0, Reason::Stalled);
}

#[test]
fn the_time_of_a_backend() {
    let script = "while :; do echo working; sleep 0.02; done";
    let done = Fake::new().backend("x", script, json!({"timeout": "200ms"})).run();
    assert_eq!(done.failure(), "x: it took more than 0 s");
}

#[test]
fn who_decides_when_it_stalls() {
    let mut fake = Fake::new()
        .backend("hang", "echo 'touching files'; exec sleep 60", json!({"fallback": ["next"]}))
        .backend("next", "cat", json!({"idle_timeout": "1m"}));
    fake.request.idle_timeout = Some(IDLE);
    fake.request.context = "CONTEXT".into();
    for policy in [OnStall::Ask, OnStall::Fail] {
        fake.request.on_stall = policy;
        let done = fake.run();
        assert_eq!(unavailable(&done).1, "hang");
        assert_eq!(done.started.len(), 1);
    }
    fake.request.on_stall = OnStall::Fallback;
    let done = fake.run();
    // The next one repeats what it was told.
    let text = done.text();
    assert!(text.starts_with("CONTEXT\n\nAnother agent (hang)"), "{text}");
    assert!(text.contains("stopped responding") && text.ends_with("Original task:\nBRIEF"), "{text}");
    assert!(done.transcript().contains("next goes on."));
}

#[test]
fn the_next_one_knows_what_was_done() {
    let script = r#"cat >/dev/null
echo '{"type":"item.started","item":{"id":"1","type":"command_execution","command":"go build"}}'
echo '{"type":"item.completed","item":{"id":"1","type":"command_execution","exit_code":0}}'
echo '{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"It builds"}}'
exec sleep 60"#;
    let codex = json!({"response": {"format": "jsonl", "pointer": "/item/text"}, "fallback": ["last"]});
    let mut fake =
        Fake::new().backend("codex", script, codex).backend("last", "cat", json!({"idle_timeout": "1m"}));
    fake.request.idle_timeout = Some(IDLE);
    let done = fake.run();
    assert!(done.text().contains("- Bash: go build") && done.text().contains("It builds"), "{}", done.text());
}

#[test]
fn the_last_one_has_nobody_to_go_on() {
    let hang = "exec sleep 60";
    let mut fake = Fake::new().backend("a", hang, json!({"fallback": ["b"]})).backend("b", hang, json!({}));
    fake.request.idle_timeout = Some(IDLE);
    assert_eq!(unavailable(&fake.run()).1, "b");
}
