//! What Claude Code runs: whatever happens, it must not notice.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::{HookOutput, Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, home, run_with_input};

fn in_session(home: &Path, args: &[&str]) -> Command {
    let mut command = bc(home, args);
    command.env("BC_SESSION", "k3f9").env("BC_RUN", "12");
    command
}

#[track_caller]
fn assert_silent(output: &Output) {
    assert!(output.status.success());
    assert_eq!((&*output.stdout, &*output.stderr), (&b""[..], &b""[..]));
}

#[test]
fn reports_the_event_and_prints_the_answer() {
    let core = Core::new();
    let payload = json!({"prompt": "hola", "session_id": "c1"});
    let command = in_session(core.home.path(), &["hook", "UserPromptSubmit"]);
    let output = run_with_input(command, payload.to_string().as_bytes());
    assert!(output.status.success());
    assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), json!({"decision": "block"}));
    let expected =
        json!({"op": "hook", "session": "k3f9", "run": 12, "event": "UserPromptSubmit", "payload": payload});
    assert_eq!(core.requests(), [expected]);
}

#[test]
fn a_huge_tool_result_is_not_sent() {
    let core = Core::answering(|request| match request {
        Request::Hook { .. } => Some(Reply::Hook(HookOutput::default())),
        _ => None,
    });
    let small = json!({"tool_name": "Read", "tool_input": {"file_path": "/a"}});
    let mut payload = small.clone();
    payload["tool_response"] = "x".repeat(1 << 20).into();
    let command = in_session(core.home.path(), &["hook", "PostToolUse"]);
    assert_silent(&run_with_input(command, payload.to_string().as_bytes()));
    assert_eq!(core.requests()[0]["payload"], small);
}

#[test]
fn a_permission_waits_for_the_user() {
    let wait = Duration::from_secs(6); // longer than any other hook
    let ask = |answer: Option<Value>| {
        let core = Core::answering(move |request| match request {
            Request::Hook { .. } => {
                thread::sleep(wait);
                Some(Reply::Hook(HookOutput { stdout: answer.clone() }))
            }
            _ => None,
        });
        let started = Instant::now();
        let command = in_session(core.home.path(), &["hook", "PermissionRequest"]);
        let output = run_with_input(command, b"{\"tool_name\":\"Bash\"}");
        assert!(started.elapsed() >= wait);
        assert_eq!(core.requests()[0]["payload"], json!({"tool_name": "Bash"}));
        output
    };
    let answer = json!({"hookSpecificOutput": {"decision": {"behavior": "allow"}}});
    thread::scope(|s| {
        s.spawn(|| {
            let output = ask(Some(answer.clone()));
            assert!(output.status.success());
            assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), answer);
        });
        // Answered in the terminal.
        s.spawn(|| assert_silent(&ask(None)));
    });
}

#[test]
fn a_permission_is_silent_if_the_core_goes_away() {
    // The panic of its thread closes the connection without an answer.
    let core = Core::answering(|request| match request {
        Request::Hook { .. } => panic!("expected: the core goes away"),
        _ => None,
    });
    let command = in_session(core.home.path(), &["hook", "PermissionRequest"]);
    assert_silent(&run_with_input(command, b"{}"));
    assert_eq!(core.requests().len(), 1);
}

#[test]
fn a_permission_does_not_wait_for_a_core_that_does_not_connect() {
    let home = home();
    // Listens, but never says hello.
    let _listener = bc_proto::UnixListener::bind(home.path().join("core.sock")).unwrap();
    let started = Instant::now();
    assert_silent(&run_with_input(in_session(home.path(), &["hook", "PermissionRequest"]), b"{}"));
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn silent_without_a_session_or_with_a_bad_payload() {
    let core = Core::new();
    assert_silent(&run_with_input(bc(core.home.path(), &["hook", "Stop"]), b"{}"));
    for payload in ["", "{", "nope"] {
        for args in [&["hook", "Stop"][..], &["hook", "PostToolUse"], &["statusline"]] {
            assert_silent(&run_with_input(in_session(core.home.path(), args), payload.as_bytes()));
        }
    }
    // More than it accepts: read to the end, and ignored.
    let command = in_session(core.home.path(), &["hook", "Stop"]);
    assert_silent(&run_with_input(command, " ".repeat(17 << 20).as_bytes()));
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn silent_without_a_core_and_does_not_start_it() {
    let home = home();
    for event in ["PreToolUse", "SessionStart", "PermissionRequest"] {
        assert_silent(&run_with_input(in_session(home.path(), &["hook", event]), b"{}"));
    }
    run_with_input(in_session(home.path(), &["statusline"]), b"{}");
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn a_tool_that_may_be_refused_goes_on_without_a_core() {
    let home = home();
    for tool in ["Read", "Agent", "Task"] {
        let payload = json!({"tool_name": tool, "tool_input": {}, "cwd": "/"}).to_string();
        let started = Instant::now();
        let command = in_session(home.path(), &["hook", "PreToolUse"]);
        assert_silent(&run_with_input(command, payload.as_bytes()));
        assert!(started.elapsed() < Duration::from_secs(2), "{tool}: nobody to wait for");
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn silent_when_the_core_refuses() {
    let core = Core::answering(|_| Some(Reply::Error("no such session".into())));
    assert_silent(&run_with_input(in_session(core.home.path(), &["hook", "Stop"]), b"{}"));
}

#[test]
fn the_core_answers_the_question_tool_of_claude() {
    let answer = json!({"hookSpecificOutput": {"permissionDecision": "deny"}});
    let reply = answer.clone();
    let core = Core::answering(move |request| match request {
        Request::Hook { .. } => {
            thread::sleep(Duration::from_secs(1)); // more than for other tools
            Some(Reply::Hook(HookOutput { stdout: Some(reply.clone()) }))
        }
        _ => None,
    });
    let payload = json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": []}});
    let command = in_session(core.home.path(), &["hook", "PreToolUse"]);
    let output = run_with_input(command, payload.to_string().as_bytes());
    assert_eq!(serde_json::from_slice::<Value>(&output.stdout).unwrap(), answer);
    assert_eq!(core.requests()[0]["payload"], payload);
    // Without a core, there is no other place to ask.
    let command = in_session(home().path(), &["hook", "PreToolUse"]);
    assert_silent(&run_with_input(command, payload.to_string().as_bytes()));
}

/// How long it takes with a core that never answers.
fn time_with_a_stuck_core(args: &[&str]) -> (Duration, Output) {
    let core = Core::answering(|_| {
        thread::sleep(Duration::from_secs(60));
        None
    });
    let started = Instant::now();
    let output = run_with_input(in_session(core.home.path(), args), b"{}");
    (started.elapsed(), output)
}

#[test]
fn gives_up_on_a_core_that_never_answers() {
    for event in ["PreToolUse", "PostToolUse"] {
        let (time, output) = time_with_a_stuck_core(&["hook", event]);
        assert_silent(&output);
        assert!(time < Duration::from_secs(2), "{event}: {time:?}");
    }
    let (time, output) = time_with_a_stuck_core(&["statusline"]);
    assert_eq!(output.stdout, b"bcode\n");
    assert!(time < Duration::from_secs(2), "{time:?}");
    // The answer to these matters, so it waits more, but not forever.
    let (time, output) = time_with_a_stuck_core(&["hook", "Stop"]);
    assert_silent(&output);
    assert!((Duration::from_secs(4)..Duration::from_secs(8)).contains(&time), "{time:?}");
}

#[test]
fn statusline_reports_and_prints_the_default_line() {
    let core = Core::new();
    let payload = json!({"model": {"display_name": "Opus"}, "context_window": {"used_percentage": 42}});
    let command = in_session(core.home.path(), &["statusline"]);
    let output = run_with_input(command, payload.to_string().as_bytes());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "bcode · Opus · ctx 42%\n");
    assert_eq!(
        core.requests(),
        [json!({"op": "status_line", "session": "k3f9", "run": 12, "payload": payload})]
    );
}

#[test]
fn statusline_prints_the_line_of_the_user() {
    let core = Core::new();
    let project = home();
    fs::create_dir(project.path().join(".claude")).unwrap();
    let settings = json!({"statusLine": {"type": "command", "command": "printf mine:; cat"}});
    fs::write(project.path().join(".claude/settings.json"), settings.to_string()).unwrap();
    let mut command = in_session(core.home.path(), &["statusline"]);
    command.env("CLAUDE_PROJECT_DIR", project.path());
    let output = run_with_input(command, b"{\"a\":1}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "mine:{\"a\":1}");
    assert_eq!(core.requests().len(), 1);
}
