use bc_proto::*;
use serde_json::json;

use crate::harness::{Client, Core};

fn user() -> Origin {
    Origin::default()
}

fn text(reply: Reply) -> String {
    match reply {
        Reply::Text(text) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn changes_merge_and_bad_ones_are_refused_whole() {
    let core = Core::new();
    let mut c = core.connect();
    let Reply::Settings(before) = c.ask(Request::Settings) else { panic!() };
    let Reply::Settings(after) = c.ask(Request::ChangeSettings {
        origin: user(),
        changes: json!({"agent_idle_minutes": 5, "retention": {"log_days": 7}}),
    }) else {
        panic!()
    };
    assert_eq!(after.agent_idle_minutes, 5);
    assert_eq!(after.retention.log_days, 7);
    assert_eq!(after.retention.transcript_days, before.retention.transcript_days, "the rest stays");
    // Unknown fields, wrong values and too big numbers change nothing.
    for changes in [
        json!({"agent_idle_minutes": 5, "nope": true}),
        json!({"agent_idle_minutes": "soon"}),
        json!({"agent_idle_minutes": 99_999_999}),
        json!({"retention": {"log_days": -1}}),
    ] {
        c.error(Request::ChangeSettings { origin: user(), changes });
    }
    let Reply::Settings(still) = c.ask(Request::Settings) else { panic!() };
    assert_eq!(still, after);
}

#[test]
fn settings_are_kept_across_a_restart() {
    let mut core = Core::new();
    let mut c = core.connect();
    c.ask(Request::ChangeSettings { origin: user(), changes: json!({"agent_idle_minutes": 3}) });
    drop(c);
    core.restart();
    let Reply::Settings(settings) = core.connect().ask(Request::Settings) else { panic!() };
    assert_eq!(settings.agent_idle_minutes, 3);
}

#[test]
fn prompts_are_overridden_checked_and_reset() {
    let core = Core::new();
    let mut c = core.connect();
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    let key = all[0].key.clone();
    assert!(all.iter().all(|p| p.text.is_none() && p.problem.is_none()));
    // An empty prompt does not work: refused, nothing saved.
    c.error(Request::SetPrompt { origin: user(), key: key.clone(), text: Some("   ".into()) });
    c.ok(Request::SetPrompt { origin: user(), key: key.clone(), text: Some("Hello there".into()) });
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    assert_eq!(all.iter().find(|p| p.key == key).unwrap().text.as_deref(), Some("Hello there"));
    c.ok(Request::SetPrompt { origin: user(), key: key.clone(), text: None });
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    assert!(all.iter().find(|p| p.key == key).unwrap().text.is_none());
}

#[test]
fn the_export_imports_into_itself_and_names_missing_projects() {
    let core = Core::new();
    let mut c = core.connect();
    let project = core.project();
    let first = text(c.ask(Request::ExportConfig));
    assert!(first.contains("version: 1"), "{first}");
    let Reply::Imported(imported) = c.ask(Request::ImportConfig { origin: user(), text: first.clone() })
    else {
        panic!()
    };
    assert!(imported.missing_projects.is_empty());
    assert_eq!(text(c.ask(Request::ExportConfig)), first, "export, import, export is the same");
    // A project that is not here is listed, and nothing else is refused.
    let other = format!("{first}\n");
    let other = other.replace(&format!("{}:", project.name), "Nowhere:");
    let Reply::Imported(imported) = c.ask(Request::ImportConfig { origin: user(), text: other }) else {
        panic!()
    };
    assert_eq!(imported.missing_projects, ["Nowhere"]);
}

#[test]
fn an_import_that_does_not_check_changes_nothing() {
    let core = Core::new();
    let mut c = core.connect();
    let before = text(c.ask(Request::ExportConfig));
    let bad = [
        "version: 2\n".to_string(),
        "version: 1\nsurprise: true\n".into(),
        "version: 1\nsettings:\n  agent_idle_minutes: 99999999\n".into(),
        "version: 1\nprompts:\n  no.such.prompt: text\n".into(),
        "not: [yaml".into(),
    ];
    for text in bad {
        c.error(Request::ImportConfig { origin: user(), text });
    }
    assert_eq!(text(c.ask(Request::ExportConfig)), before);
}

fn set_backend(c: &mut Client, name: &str, spec: serde_json::Value) {
    c.ok(Request::SetBackend { name: name.into(), spec: Some(spec) });
}

fn import_backends_none(c: &mut Client) -> String {
    c.error(Request::ImportConfig { origin: user(), text: "version: 1\nbackends: {}\n".into() })
}

#[test]
fn a_backend_that_a_workflow_uses_is_not_dropped_by_an_import() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let spec = core.script("shop", "cat > /dev/null");
    set_backend(&mut c, "shop", spec);
    let mut config = project.config.clone();
    config.writer = AgentChoice { backend: Some("shop".into()), ..AgentChoice::default() };
    c.project(Request::SetConfig { origin: user(), project: project.id, config });
    let refused = import_backends_none(&mut c);
    assert!(refused.contains("project tienda uses shop in its workflow"), "{refused}");
    let error = c.error(Request::SetBackend { name: "shop".into(), spec: None });
    assert!(error.contains("uses shop"), "{error}");
    assert!(text(c.ask(Request::ExportConfig)).contains("shop:"), "nothing changed");
}

#[test]
fn a_backend_that_the_memory_uses_is_not_dropped_by_an_import() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let spec = core.script("mem", "cat > /dev/null");
    set_backend(&mut c, "mem", spec);
    c.ask(Request::ChangeSettings { origin: user(), changes: json!({"memory": {"backend": "mem"}}) });
    let refused = import_backends_none(&mut c);
    assert!(refused.contains("memory uses mem"), "{refused}");
}

#[test]
fn a_backend_that_a_running_agent_uses_is_not_dropped_by_an_import() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let spec = core.script("slow", "cat > /dev/null; wait_for never");
    set_backend(&mut c, "slow", spec);
    let agent = c.agent(Request::StartAgent(StartAgent {
        origin: Origin { directory: core.path("api"), ..Origin::default() },
        role: "implement".into(),
        brief: "wait".into(),
        files: vec![],
        choice: AgentChoice { backend: Some("slow".into()), ..AgentChoice::default() },
        notify: false,
    }));
    let refused = import_backends_none(&mut c);
    assert!(refused.contains(&format!("agent {} runs with slow", agent.id)), "{refused}");
    // Once the agent is over, the backend can go.
    c.ok(Request::StopAgent { agent: agent.id.clone() });
    c.wait(|s| s.agent(&agent.id).is_some_and(|a| !a.active()));
    assert!(matches!(
        c.ask(Request::ImportConfig { origin: user(), text: "version: 1\nbackends: {}\n".into() }),
        Reply::Imported(_)
    ));
}

#[test]
fn memory_settings_are_checked_and_a_partial_change_keeps_the_rest() {
    let mut core = Core::new();
    let mut c = core.connect();
    for changes in [
        json!({"memory": {"model": "bad model!"}}),
        json!({"memory": {"backend": "no-such-backend"}}),
        json!({"memory": {"nope": 1}}),
        json!([]),
    ] {
        c.error(Request::ChangeSettings { origin: user(), changes });
    }
    let Reply::Settings(first) = c.ask(Request::ChangeSettings {
        origin: user(),
        changes: json!({"memory": {"extract": false, "model": "haiku"}}),
    }) else {
        panic!()
    };
    assert!(!first.memory.extract && first.memory.model == "haiku" && !first.memory.enabled);
    let Reply::Settings(second) = c
        .ask(Request::ChangeSettings { origin: user(), changes: json!({"memory": {"model_search": false}}) })
    else {
        panic!()
    };
    assert!(!second.memory.model_search, "the change");
    assert!(!second.memory.extract && second.memory.model == "haiku", "a field left out keeps its value");
    drop(c);
    core.restart();
    let Reply::Settings(after) = core.connect().ask(Request::Settings) else { panic!() };
    assert_eq!(after.memory, second.memory, "kept across a restart");
}

#[test]
fn a_saved_prompt_that_does_not_work_says_why_and_the_default_is_used() {
    let core = Core::new();
    let mut c = core.connect();
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    let key = all[0].key.clone();
    // Written past the check, as a hand edit of the store would.
    let broken = "{{ never closed";
    c.error(Request::SetPrompt { origin: user(), key: key.clone(), text: Some(broken.into()) });
    let store = bc_store::Store::open(&core.path("bc.db")).unwrap();
    store.set_prompt_override(&key, Some(broken)).unwrap();
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    let shown = all.iter().find(|p| p.key == key).unwrap();
    assert_eq!(shown.text.as_deref(), Some(broken));
    assert!(shown.problem.as_deref().is_some_and(|why| !why.is_empty()), "{shown:?}");
    // Setting it back to the default clears the problem.
    c.ok(Request::SetPrompt { origin: user(), key: key.clone(), text: None });
    let Reply::Prompts(all) = c.ask(Request::Prompts) else { panic!() };
    assert!(all.iter().find(|p| p.key == key).unwrap().problem.is_none());
}

#[test]
fn the_memory_backend_cannot_be_removed_while_the_memory_uses_it() {
    let core = Core::new();
    let mut c = core.connect();
    let spec = core.script("mem", "cat > /dev/null");
    c.ok(Request::SetBackend { name: "mem".into(), spec: Some(spec) });
    c.ask(Request::ChangeSettings { origin: user(), changes: json!({"memory": {"backend": "mem"}}) });
    let refused = c.error(Request::SetBackend { name: "mem".into(), spec: None });
    assert!(refused.contains("memory uses mem"), "{refused}");
    c.ask(Request::ChangeSettings { origin: user(), changes: json!({"memory": {"backend": "claude"}}) });
    c.ok(Request::SetBackend { name: "mem".into(), spec: None });
}

#[test]
fn an_import_tells_the_watchers_what_it_changed() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let before = text(c.ask(Request::ExportConfig));
    assert!(before.contains("auto_approve: false") && before.contains("agent_idle_minutes: 10"), "{before}");
    let mut watcher = core.connect();
    let Reply::Snapshot(_) = watcher.ask(Request::Subscribe) else { panic!() };
    let after = before
        .replace("auto_approve: false", "auto_approve: true")
        .replace("agent_idle_minutes: 10", "agent_idle_minutes: 7");
    let Reply::Imported(_) = c.ask(Request::ImportConfig { origin: user(), text: after }) else { panic!() };
    let (mut settings, mut config) = (false, false);
    while !(settings && config) {
        let event: Event = receive(&mut watcher.0).unwrap().unwrap();
        match event.change {
            Change::Settings(s) => settings = s.agent_idle_minutes == 7,
            Change::Project(p) => config |= p.id == project.id && p.config.auto_approve,
            _ => {}
        }
    }
    assert!(c.snapshot().projects.iter().any(|p| p.id == project.id && p.config.auto_approve));
}

#[test]
fn a_change_of_retention_keeps_the_money_and_what_is_recent() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    core.script(
        "headless",
        r#"cat > /dev/null; printf '%s\n' '{"type":"result","result":"ok","total_cost_usd":0.25}'"#,
    );
    let agent = c.agent(Request::StartAgent(StartAgent {
        origin: Origin { directory: core.path("api"), ..Origin::default() },
        role: "implement".into(),
        brief: "do it".into(),
        files: vec![],
        choice: AgentChoice::default(),
        notify: false,
    }));
    c.wait(|s| s.agent(&agent.id).is_some_and(|a| !a.active()));
    // The days are the least the user may say: nothing of today goes.
    c.ask(Request::ChangeSettings {
        origin: user(),
        changes: json!({"retention": {"log_days": 1, "transcript_days": 1}}),
    });
    assert!(c.snapshot().agent(&agent.id).is_some(), "a recent agent stays");
    let Reply::Usage(report) = c.ask(Request::Usage {
        filter: UsageFilter { project: None, plan: None, since: None, until: None },
        by: UsageBy::Day,
    }) else {
        panic!()
    };
    assert_eq!(report.total.cost, Some(Usd(250_000_000)));
}

#[test]
fn an_invalid_backend_is_refused_and_nothing_is_saved() {
    let core = Core::new();
    let mut c = core.connect();
    let Reply::Backends(before) = c.ask(Request::Backends) else { panic!() };
    // Without a command, with a reserved name, and with a fallback that does not exist.
    let refused = [
        (Some("nocmd"), json!({"args": []})),
        (Some("claude"), json!({"command": "sh"})),
        (Some("broken"), json!({"command": "sh", "fallback": ["nope"]})),
    ];
    for (name, spec) in refused {
        let error = c.error(Request::SetBackend { name: name.unwrap().into(), spec: Some(spec) });
        assert!(!error.is_empty(), "{name:?}");
    }
    let Reply::Backends(after) = c.ask(Request::Backends) else { panic!() };
    assert_eq!(after.len(), before.len(), "nothing was written");
}
