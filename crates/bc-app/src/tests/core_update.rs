//! A core that is not of this version: offered a restart, and told what it
//! takes. Nothing restarts by itself.

use bc_proto::PROTOCOL;

use super::*;

fn running(version: &str, protocol: u32) -> bc_client::Running {
    let state = json!({
        "sessions": [
            { "id": 1, "kind": "claude", "status": "running", "name": "api" },
            { "id": 2, "kind": "shell", "status": "running", "name": "logs" }
        ],
        "agents": [ { "status": "running" } ]
    });
    bc_client::Running { version: version.into(), protocol, state: Some(state) }
}

#[gpui_kit::test]
async fn a_core_of_the_same_protocol_is_offered_a_restart(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.running.lock() = Some(running("0.9.0", PROTOCOL));
    let mut ui = Ui::new(cx, link).await;
    ui.link.update(Update::Running { version: "0.9.0".into() });
    ui.snapshot(vec![]);
    assert!(ui.sees("restart-notice"));
    // Shells and agents would be lost: the user agrees first.
    ui.click("restart-notice");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    assert!(ui.link.asked().is_empty());
    ui.press("escape");
    assert!(ui.link.asked().is_empty());
    ui.click("restart-notice");
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!("restart")]);
}

#[gpui_kit::test]
async fn a_core_of_the_same_version_is_not_offered_anything(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.running.lock() = Some(running(env!("CARGO_PKG_VERSION"), PROTOCOL));
    let mut ui = Ui::new(cx, link).await;
    ui.link.update(Update::Running { version: env!("CARGO_PKG_VERSION").into() });
    ui.snapshot(vec![]);
    assert!(!ui.sees("restart-notice"));
}

#[gpui_kit::test]
async fn a_core_of_another_protocol_says_what_a_restart_takes(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.running.lock() = Some(running("0.8.0", PROTOCOL - 1));
    let mut ui = Ui::new(cx, link).await;
    ui.link.update(Update::OtherVersion);
    ui.settle();
    assert!(ui.sees("restart-core"));
    ui.click("restart-core");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    assert!(ui.link.asked().is_empty());
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!("restart")]);
}

#[gpui_kit::test]
async fn a_core_whose_state_cannot_be_read_still_restarts_on_request(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    // Not even a state: the window restarts without a list.
    *link.running.lock() =
        Some(bc_client::Running { version: "0.8.0".into(), protocol: PROTOCOL - 1, state: None });
    let mut ui = Ui::new(cx, link).await;
    ui.link.update(Update::OtherVersion);
    ui.settle();
    ui.click("restart-core");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!("restart")]);
}

#[test]
fn the_notes_list_what_comes_back_and_what_is_lost() {
    use crate::core::{Note, restart_notes};
    use bc_client::Impact;
    let impact = Impact {
        claude: vec!["api".into()],
        shells: vec!["logs".into()],
        agents: 2,
        stages: 1,
        readable: true,
    };
    let notes = restart_notes(&impact);
    assert_eq!(notes[0], Note::Heading("These Claude sessions come back:"));
    assert_eq!(notes[1], Note::Item("api".into()));
    assert!(notes.contains(&Note::Heading("These shells end:")));
    assert!(notes.contains(&Note::Item("logs".into())));
    assert!(notes.contains(&Note::Text("2 agents at work are interrupted.".into())));
    assert!(
        notes.iter().any(|n| matches!(n, Note::Text(t) if t.starts_with("1 plan stage that was running")))
    );
}

#[test]
fn many_names_are_capped_and_counted_and_singulars_are_singular() {
    use crate::core::{Note, restart_notes};
    use bc_client::Impact;
    let shells: Vec<String> = (1..=7).map(|n| format!("shell {n}")).collect();
    let impact = Impact { shells, agents: 1, readable: true, ..Impact::default() };
    let notes = restart_notes(&impact);
    assert_eq!(notes.iter().filter(|n| matches!(n, Note::Item(_))).count(), 5);
    assert!(notes.contains(&Note::More(2)));
    assert!(notes.contains(&Note::Text("1 agent at work is interrupted.".into())));
    assert!(!notes.iter().any(|n| matches!(n, Note::Text(t) if t.contains("agent(s)"))));
}

#[test]
fn an_unreadable_state_says_so_and_nothing_is_called_nothing() {
    use crate::core::{Note, restart_notes};
    use bc_client::Impact;
    let notes = restart_notes(&Impact::default());
    assert!(matches!(&notes[..], [Note::Text(t)] if t.contains("could not be read")));
    let idle = restart_notes(&Impact { readable: true, ..Impact::default() });
    assert_eq!(idle, [Note::Text("Nothing is running, so nothing is lost.".into())]);
}
