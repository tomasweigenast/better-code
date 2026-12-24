use std::sync::Arc;

use bc_agents::{Hooked, Role, presets};
use bc_proto::{Tokens, Usage, Usd, What};
use serde_json::{Value, json};

use crate::fake::{Fake, alive};

fn preset(name: &str) -> Value {
    let mut spec = serde_json::to_value(&presets()[name]).unwrap();
    spec.as_object_mut().unwrap().remove("fallback");
    spec
}

#[test]
fn claude() {
    let mut fake = Fake::claude(
        r#"echo "$PWD|$BC_SESSION|$BC_DELEGATED|$BC_ROLE|$BC_AGENT|$BC_HOME|$HOME" > env
printf '%s\n' "$@" > args
cat > brief
echo warning >&2
echo '{"type":"system","subtype":"init"}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"/a.go"}}]}}'
echo '{"type":"result","subtype":"success","result":"All good","is_error":false}'"#,
    );
    fake.request.role = Role::find("review").unwrap();
    fake.request.context = "CONTEXT".into();
    fake.request.env.push(("BC_SESSION".into(), "parent".into()));
    fake.request.vars = vec![("BC_HOME".into(), "/bc".into())];
    let done = fake.run();
    let answer = done.result.as_ref().unwrap();
    assert_eq!((answer.text.as_str(), answer.backend.as_str()), ("All good", "claude"));
    assert_eq!(answer.model.as_deref(), Some("sonnet"));
    let cwd = fake.dir.path().canonicalize().unwrap();
    let env = fake.read("env");
    let (dir, env) = env.split_once('|').unwrap();
    assert_eq!(std::path::Path::new(dir).canonicalize().unwrap(), cwd);
    assert_eq!(env, "|1|review|claude/sonnet|/bc|");
    assert_eq!(fake.read("brief"), "CONTEXT\n\nBRIEF");
    assert!(fake.read("args").contains("--no-session-persistence"));
    assert_eq!(done.started.len(), 1);
    assert_eq!(done.entries[0], What::Brief { role: "review".into(), text: "CONTEXT\n\nBRIEF".into() });
    for what in [What::Output { text: "warning\n".into() }, What::Text { text: "Looking.".into() }] {
        assert!(done.entries.contains(&what), "{}", done.transcript());
    }
}

#[test]
fn what_the_result_says_it_used_is_told_even_when_the_run_fails() {
    let result = r#"echo '{"type":"result","result":"x","is_error":false,"total_cost_usd":0.0125,"usage":{"input_tokens":3,"output_tokens":40,"cache_read_input_tokens":500,"cache_creation_input_tokens":60}}'"#;
    let done = Fake::claude(result).run();
    assert!(done.result.is_ok());
    let spent = Usage {
        cost: Some(Usd(12_500_000)),
        tokens: Some(Tokens { input: 3, output: 40, cache_read: 500, cache_write: 60 }),
        unknown: 0,
    };
    assert_eq!(done.usage, [(spent, None)]);

    let failed = r#"echo '{"type":"result","result":"no credit","is_error":true,"total_cost_usd":0.5}'"#;
    let done = Fake::claude(failed).run();
    assert_eq!(done.failure(), "claude: the run ended with an error: no credit");
    assert_eq!(done.usage.len(), 1);
    assert_eq!(done.usage[0].0, Usage { cost: Some(Usd(500_000_000)), tokens: None, unknown: 0 });

    // Without a result there is nothing to say: no cost, not zero.
    let done = Fake::claude("echo '{\"type\":\"system\"}'; exit 3").run();
    assert!(done.usage.is_empty());
}

#[test]
fn codex_tells_tokens_and_no_cost() {
    let turns = r#"echo '{"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":7}}'
echo '{"type":"turn.completed","usage":{"input_tokens":1,"cached_input_tokens":0,"output_tokens":2}}'"#;
    let done = Fake::new().backend("codex", &format!("{CODEX}{turns}"), preset("codex")).run();
    assert_eq!(done.text(), "Finished");
    let tokens = |input, output, cache_read| Usage {
        cost: None,
        tokens: Some(Tokens { input, output, cache_read, cache_write: 0 }),
        unknown: 0,
    };
    assert_eq!(done.usage.len(), 2);
    assert_eq!(done.usage[0], (tokens(10, 7, 4), None));
    assert_eq!(done.usage[1].0, tokens(1, 2, 0));
}

/// Codex that has these features, and fails if it is told to disable another.
fn codex_with(features: &str) -> String {
    format!(
        r#"if [ "$1" = features ]; then echo asked >> asks; {features}; fi
echo "$@" > args
{CODEX}"#
    )
}

#[test]
fn codex_starts_no_agents() {
    let list = "printf '%s\n' 'apps  stable  true' 'multi_agent  deprecated  true' 'multi_agent_v2  stable  true'; exit";
    let mut fake = Fake::new().backend("codex", &codex_with(list), preset("codex"));
    fake.request.role = Role::find("implement").unwrap();
    assert_eq!(fake.run().text(), "Finished");
    let args = "exec --disable multi_agent --disable multi_agent_v2 --json --ephemeral -";
    assert_eq!(fake.read("args"), args);
    assert_eq!(fake.run().text(), "Finished");
    assert_eq!((fake.read("args").as_str(), fake.read("asks").as_str()), (args, "asked"), "it is asked once");
    // Who only reads goes without the apps too.
    fake.request.role = Role::find("review").unwrap();
    assert_eq!(fake.run().text(), "Finished");
    let args = "exec --disable apps --disable multi_agent --disable multi_agent_v2 --json --ephemeral -";
    assert_eq!((fake.read("args").as_str(), fake.read("asks").as_str()), (args, "asked"));
}

#[test]
fn codex_is_not_told_to_disable_what_it_does_not_have() {
    for list in [
        "echo 'other  stable  true'; exit",
        "echo 'apps  stable  false'; exit",
        "echo 'multi_agent  stable  false'; exit",
        "exit 2",
    ] {
        let fake = Fake::new().backend("codex", &codex_with(list), preset("codex"));
        assert_eq!(fake.run().text(), "Finished", "{list}");
        assert_eq!(fake.read("args"), "exec --json --ephemeral -", "{list}");
    }
}

#[test]
fn the_arguments_that_the_user_chose_stay() {
    let list = "printf '%s\\n' 'apps  stable  true' 'multi_agent  stable  true'; exit";
    for (own, asks, expected) in [
        (vec!["multi_agent", "--enable", "apps"], "", "--enable multi_agent --enable apps"),
        (vec!["multi_agent"], "asked", "--disable apps --enable multi_agent"),
        (vec!["apps"], "asked", "--disable multi_agent --enable apps"),
    ] {
        let mut spec = preset("codex");
        spec["args"] = json!([&["exec", "--enable"], &own[..], &["--json", "-"]].concat());
        let fake = Fake::new().backend("codex", &codex_with(list), spec);
        assert_eq!(fake.run().text(), "Finished");
        let expected = format!("exec {expected} --json -");
        assert_eq!((fake.read("args"), fake.read("asks").as_str()), (expected, asks));
    }
}

#[test]
fn opencode_starts_no_agents() {
    let script = r#"echo "$OPENCODE_CONFIG_CONTENT""#;
    let mut fake = Fake::new().backend("opencode", script, preset("opencode"));
    assert_eq!(fake.run().text(), r#"{"permission":{"task":"deny"}}"#);
    fake.request.env.push(("OPENCODE_CONFIG_CONTENT".into(), "{}".into()));
    assert_eq!(fake.run().text(), "{}", "the user has their own");
    let mut spec = preset("opencode");
    spec["env"] = json!({"values": {"OPENCODE_CONFIG_CONTENT": "{ }"}});
    assert_eq!(Fake::new().backend("opencode", script, spec).run().text(), "{ }");
    assert_eq!(Fake::text(script).run().text(), "", "only opencode");
}

#[test]
fn claude_failures() {
    let run = |script: &str| Fake::claude(script).run().failure().to_owned();
    assert_eq!(run("echo oops >&2; exit 3"), "claude: exit status: 3: oops");
    let result = |text: &str| format!(r#"echo '{{"type":"result","result":"{text}","is_error":true}}'"#);
    assert_eq!(run(&result("no credit")), "claude: the run ended with an error: no credit");
    assert_eq!(run(&format!("{}; exit 1", result("no credit"))), "claude: exit status: 1: no credit");
    assert_eq!(run("cat >/dev/null"), "claude: it ended without an answer.");
    assert_eq!(run("kill -9 $$"), "claude: signal: 9 (SIGKILL): it did not say why");
}

/// Claude Code that uses a tool, with a result that is an error or not.
fn uses(tool: &str, error: bool) -> String {
    let used = json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t", "name": tool, "input": {}}]}});
    let result = json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "content": "x", "is_error": error}]}});
    format!(
        "cat >/dev/null\necho '{used}'\necho '{result}'\necho $$ > pid\n{}",
        r#"[ -e quick ] || sleep 60; echo '{"type":"result","result":"done"}'"#
    )
}

#[test]
fn claude_is_stopped_if_it_changes_something_without_the_hook() {
    for tool in ["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash"] {
        let mut fake = Fake::claude(&uses(tool, false));
        fake.request.hooked = Some(Arc::new(|| false));
        let done = fake.run();
        let error = done.failure();
        assert!(error.contains("did not run the hook") && error.contains(tool), "{error}");
        assert!(done.transcript().contains("ToolResult"), "what it did is told");
        assert!(done.started.iter().all(|(pid, _)| !alive(&pid.to_string())), "{tool}: it goes on");
    }
}

#[test]
fn claude_goes_on_if_there_is_nothing_that_the_hook_should_have_seen() {
    let never: Hooked = Arc::new(|| false);
    let always: Hooked = Arc::new(|| true);
    for (tool, error, hooked) in [
        ("Read", false, Some(never.clone())),
        // Refused before the hook, such as an edit of a file that it did not read.
        ("Edit", true, Some(never)),
        ("Edit", false, Some(always)),
        ("Edit", false, None),
    ] {
        let mut fake = Fake::claude(&uses(tool, error));
        std::fs::write(fake.path("quick"), "").unwrap();
        fake.request.hooked = hooked;
        assert_eq!(fake.run().text(), "done", "{tool}, error: {error}");
    }
}

#[test]
fn text_is_shown_as_it_comes() {
    let fake = Fake::text(r#"echo "[$BC_SESSION] $NO_COLOR"; printf half; echo err >&2; cat"#);
    let done = fake.run();
    assert_eq!(done.text(), "[] 1\nhalfBRIEF");
    assert!(done.transcript().contains("BRIEF") && done.transcript().contains("err"));
    assert_eq!(done.result.unwrap().model, None);
}

#[test]
fn json_answer() {
    let spec = json!({"response": {"format": "json", "pointer": "/response"}});
    let fake = Fake::new().backend("x", r#"cat >/dev/null; printf '{\n"response": "ok"}'"#, spec.clone());
    let done = fake.run();
    assert_eq!(done.text(), "ok");
    assert_eq!(done.entries[1..], [What::Text { text: "ok".into() }]);
    let fake = Fake::new().backend("x", "echo 'not logged in'; exit 1", spec);
    assert_eq!(fake.run().failure(), "x: exit status: 1: not logged in");
}

#[test]
fn json_lines_of_a_tool_we_do_not_know() {
    let spec = json!({"response": {"format": "jsonl", "pointer": "/t", "take": "concat"}});
    let script = r#"cat >/dev/null; echo '{"t":"a"}'; echo noise; printf '{"t":"b"}'"#;
    let done = Fake::new().backend("x", script, spec.clone()).run();
    assert_eq!(done.text(), "ab");
    assert_eq!(done.entries[1..], [What::Text { text: "ab".into() }]);
    let done = Fake::new().backend("x", "cat >/dev/null; echo please log in", spec).run();
    assert_eq!(done.failure(), "x: no matching response line: please log in");
}

const CODEX: &str = r#"
echo 'MCP server unavailable' >&2
cat >/dev/null
printf '%s\n' '{"type":"thread.started"}' '{"type":"turn.started"}'
printf '%s\n' '{"type":"item.started","item":{"id":"1","type":"command_execution","command":"git status"}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"1","type":"command_execution","exit_code":0,"aggregated_output":"clean"}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"Finished"}}'
"#;

#[test]
fn codex_diagnostics_are_not_part_of_the_transcript() {
    let done = Fake::new().backend("codex", CODEX, preset("codex")).run();
    let log = done.transcript();
    assert_eq!(done.text(), "Finished");
    assert!(log.contains("Waiting for Codex") && log.contains("git status"), "{log}");
    assert_eq!(log.matches("Finished").count(), 1);
    assert!(!log.contains("MCP server unavailable"));

    let failed = r#"echo '{"type":"turn.failed","error":{"message":"Model request failed"}}'"#;
    for (end, message) in [
        ("exit 1", "codex: exit status: 1: Model request failed: MCP server unavailable"),
        ("exit 0", "codex: Model request failed: MCP server unavailable"),
    ] {
        let done = Fake::new().backend("codex", &format!("{CODEX}{failed}\n{end}"), preset("codex")).run();
        assert_eq!(done.failure(), message);
        assert!(done.transcript().contains("Finished"));
        assert!(!done.transcript().contains("MCP server unavailable"));
    }
}

#[test]
fn command_code() {
    let script = r#"cat >/dev/null
printf '%s\n' "$*" > args
echo '{"type":"event","event":{"type":"tool_running","toolCallId":"a","toolName":"read_file","description":"Reading a.go"}}'
echo '{"type":"event","event":{"type":"message_end","content":[{"type":"text","text":"Final answer"}]}}'
echo '{"type":"result","subtype":"success","finalText":"Final answer"}'"#;
    let mut fake = Fake::new().backend("cmd", script, preset("cmd"));
    fake.request.role = Role::find("tests").unwrap();
    fake.request.add_dirs = vec!["/web".into()];
    let done = fake.run();
    assert_eq!(done.text(), "Final answer");
    assert_eq!(done.entries.len(), 3, "the answer is there only once: {}", done.transcript());
    assert_eq!(
        fake.read("args"),
        "-p --skip-onboarding --no-session --output-format json --effort medium --add-dir /web --accept-edits --yolo"
    );
}

#[test]
fn a_failure_goes_to_the_fallbacks() {
    let spec = json!({"fallback": ["ok"]});
    let fake = Fake::new().backend("bad", "exit 3", spec).backend("ok", "cat", json!({"model": "m"}));
    let done = fake.run();
    let answer = done.result.as_ref().unwrap();
    assert_eq!((answer.text.as_str(), answer.backend.as_str()), ("BRIEF", "ok"));
    assert_eq!(answer.model.as_deref(), Some("m"));
    assert_eq!(done.started.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>(), ["bad", "ok"]);
    assert!(done.transcript().contains("bad: exit status: 3. ok goes on."), "{}", done.transcript());

    let fake =
        Fake::new().backend("a", "exit 3", json!({"fallback": ["b"]})).backend("b", "exit 4", json!({}));
    assert_eq!(fake.run().failure(), "a: exit status: 3; b: exit status: 4");
}

#[test]
fn efforts_of_other_backends_are_not_passed_on() {
    let spec = |efforts: &[&str], more: Value| {
        let mut spec =
            json!({"args": ["--effort={effort}"], "efforts": efforts, "default_effort": efforts[0]});
        spec.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        spec
    };
    let mut fake = Fake::new()
        .backend("a", "exit 1", spec(&["fast", "deep"], json!({"fallback": ["b"]})))
        .backend("b", r#"printf '%s' "$1""#, spec(&["normal"], json!({})));
    fake.request.effort = Some("deep".into());
    assert_eq!(fake.run().text(), "--effort=normal");
    fake.request.effort = Some("high".into());
    let done = fake.run();
    assert_eq!(done.failure(), "backend a: unsupported effort \"high\" (allowed: fast, deep)");
    assert!(done.started.is_empty());
}
