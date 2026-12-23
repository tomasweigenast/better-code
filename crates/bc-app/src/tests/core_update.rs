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
fn the_summary_says_what_comes_back_and_what_is_lost() {
    use bc_client::Impact;
    let impact = Impact {
        claude: vec!["api".into()],
        shells: vec!["logs".into()],
        agents: 2,
        stages: 1,
        readable: true,
    };
    let text = crate::core::restart_summary(&impact);
    assert!(text.contains("come back and resume their conversation: api"), "{text}");
    assert!(text.contains("end and are not started again: logs"), "{text}");
    assert!(text.contains("2 agent(s) at work are interrupted"), "{text}");
    assert!(text.contains("1 stage(s)"), "{text}");
    let unknown = crate::core::restart_summary(&Impact::default());
    assert!(unknown.contains("could not be read"), "{unknown}");
}
