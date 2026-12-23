use bc_proto::*;
use serde_json::json;

use crate::harness::Core;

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
