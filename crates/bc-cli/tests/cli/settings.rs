use std::fs;

use serde_json::{Value, json};

use crate::fake::{Core, stderr};

fn changes(core: &Core) -> Value {
    core.requests().pop().unwrap()["changes"].clone()
}

#[test]
fn shows_and_changes_the_general_settings() {
    let core = Core::new();
    let shown = core.ok(&["config", "general"]);
    for line in [
        "telemetry            on ",
        "agent-idle-minutes   10 ",
        "memory               off ",
        "memory-model         haiku ",
    ] {
        assert!(shown.contains(line), "{shown}");
    }
    let json: Value = serde_json::from_str(&core.ok(&["config", "general", "show", "--json"])).unwrap();
    assert_eq!(json["retention"]["log_days"], 90);
    core.ok(&["config", "general", "set", "telemetry", "off"]);
    assert_eq!(changes(&core), json!({"telemetry": false}));
    core.ok(&["config", "general", "set", "log-days", "0"]);
    assert_eq!(changes(&core), json!({"retention": {"log_days": 0}}));
    core.ok(&["config", "general", "reset", "memory-model"]);
    assert_eq!(changes(&core), json!({"memory": {"model": "haiku"}}));
    assert!(core.error(&["config", "general", "set", "log-days", "many"]).contains("is not a number"));
}

#[test]
fn sets_the_editor_that_opens_folders() {
    let core = Core::new();
    assert!(core.ok(&["config", "general"]).contains("editor"));
    core.ok(&["config", "general", "set", "editor", "code --new-window"]);
    assert_eq!(changes(&core), json!({"editor": "code --new-window"}));
    core.ok(&["config", "general", "set", "editor", ""]);
    assert_eq!(changes(&core), json!({"editor": ""}));
    core.ok(&["config", "general", "reset", "editor"]);
    assert_eq!(changes(&core), json!({"editor": ""}));
}

#[test]
fn shows_and_changes_the_prompts() {
    let core = Core::new();
    assert!(core.ok(&["config", "prompts"]).contains("workflow.reject  broken  When the user"));
    let output = core.bc(&["config", "prompts", "show", "workflow.reject"]);
    assert_eq!(output.stdout, b"Again: {{ feedback\n");
    assert_eq!(stderr(&output), "your text is not used: line 1: unexpected end\nit can use feedback\n");
    assert_eq!(
        core.ok(&["config", "prompts", "show", "workflow.reject", "--default"]),
        "No: {{ feedback }}\n"
    );
    core.ok(&["config", "prompts", "set", "workflow.reject", "Do it: {{ feedback }}"]);
    let sent = core.requests().pop().unwrap();
    assert_eq!((&sent["key"], &sent["text"]), (&json!("workflow.reject"), &json!("Do it: {{ feedback }}")));
    core.ok(&["config", "prompts", "reset", "workflow.reject"]);
    assert_eq!(core.requests().pop().unwrap()["text"], Value::Null);
    assert!(core.error(&["config", "prompts", "show", "nope"]).contains("there is no prompt \"nope\""));
}

#[test]
fn takes_everything_to_a_file_and_back() {
    let core = Core::new();
    assert_eq!(core.ok(&["config", "export"]), "version: 1\n");
    let file = core.home.path().join("all.yml");
    let path = file.to_str().unwrap();
    core.ok(&["config", "export", path]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "version: 1\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let output = core.bc(&["config", "import", path]);
    assert!(output.status.success());
    assert_eq!(stderr(&output), "there is no project \"Other\" here: its settings were left out\n");
    assert_eq!(core.requests().pop().unwrap()["text"], "version: 1\n");
}

#[test]
fn a_backend_can_be_seen_as_it_is_added() {
    let core = Core::new();
    assert!(core.error(&["backends", "show", "claude"]).contains("has no spec"));
    assert!(core.error(&["backends", "show", "nope"]).contains("there is no backend"));
    let presets: Value = serde_json::from_str(&core.ok(&["backends", "presets"])).unwrap();
    assert_eq!(presets["codex"]["command"], "codex");
}
