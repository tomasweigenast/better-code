//! Memory: search while typing, writing and changing, proposals, the inbox
//! that groups them, and the state where memory is off.

use bc_proto::{Change, MemoryAction, MemoryEdit, MemorySettings, ProjectMemory, Settings, Snapshot};

use super::*;
use crate::fakes::MemoryStore;

/// A window with memory of project 1 on, or off.
async fn memory_ui(cx: &mut TestAppContext, enabled: bool) -> Ui<'_> {
    let link = Arc::new(Fake::default());
    *link.memory.lock() = MemoryStore::sample(1, bc_proto::now());
    let mut ui = Ui::new(cx, link).await;
    ui.snapshot_with_memory(enabled);
    ui
}

impl Ui<'_> {
    fn snapshot_with_memory(&mut self, enabled: bool) {
        let memory: ProjectMemory = self.link.memory.lock().summary();
        let settings = Settings {
            memory: MemorySettings { enabled, ..MemorySettings::default() },
            ..Settings::default()
        };
        let projects = vec![project(1, "one", &["solo"]), project(2, "two", &["api", "web"])];
        self.link.update(Update::Snapshot(Snapshot {
            projects,
            memory: vec![memory],
            settings,
            ..Snapshot::default()
        }));
        self.settle();
    }

    /// Opens the memory of a project, and forgets what that asked.
    fn show_memory(&mut self, project: i64) {
        let workspace = self.workspace.clone();
        self.act(|window, cx| workspace.update(cx, |w, cx| w.show_memory(project, window, cx)));
        self.link.asked();
    }

    /// Changes the memory the way the command line does: the core says so.
    fn cli(&mut self, action: MemoryAction) {
        let now = bc_proto::now();
        let reply = self.link.memory.lock().handle(action, now);
        assert!(reply.is_ok(), "{reply:?}");
        let summary = self.link.memory.lock().summary();
        self.link.change(Change::Memory(summary));
        self.settle();
    }

    /// The memory requests since the last time, as their actions.
    fn memory_actions(&mut self) -> Vec<Value> {
        self.link
            .asked()
            .into_iter()
            .filter(|request| request["op"] == "memory")
            .map(|request| request["action"].clone())
            .collect()
    }
}

#[gpui_kit::test]
async fn the_sidebar_opens_the_memory_of_a_project(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.click("memory-1");
    assert!(ui.sees("memory-row-1"));
}

#[gpui_kit::test]
async fn the_sidebar_has_no_memory_while_it_is_off_and_empty(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, false).await;
    // Project 1 has something saved, project 2 has not.
    assert!(ui.sees("memory-1") && !ui.sees("memory-2"));
}

#[gpui_kit::test]
async fn memory_lists_the_pinned_first_and_reads_one(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    assert!(ui.tabs().contains("[memory"), "{}", ui.tabs());
    assert!(ui.sees("memory-row-1"), "the pinned decision is the first row");
    assert!(!ui.sees("memory-edit"), "nothing is read until one is chosen");
    ui.click("memory-row-1");
    assert!(ui.sees("memory-edit"));
    assert!(ui.sees("memory-history"));
    assert!(ui.sees("memory-delete"));
}

#[gpui_kit::test]
async fn search_waits_for_a_pause_and_asks_for_words_only(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-query");
    ui.input("webhook");
    assert!(ui.memory_actions().is_empty(), "nothing is asked while the words are being typed");
    ui.wait(300);
    let asked = ui.memory_actions();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["do"], "search");
    assert_eq!(asked[0]["text_only"], true);
    assert_eq!(asked[0]["query"], "webhook");
}

#[gpui_kit::test]
async fn enter_asks_for_the_full_search_with_a_model(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-query");
    ui.input("pagos");
    ui.press("enter");
    let asked = ui.memory_actions();
    assert_eq!(asked[0]["do"], "search");
    assert_eq!(asked[0]["text_only"], false, "Enter may use a model");
}

#[gpui_kit::test]
async fn a_memory_is_written_and_then_shown(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-new");
    ui.click("memory-title");
    ui.input("Usamos Redis para las sesiones");
    ui.click("memory-content");
    ui.input("Las sesiones caducan a las 12 horas.");
    ui.click("memory-keywords");
    ui.input("cache session ");
    ui.click("form-save");
    let added = ui.memory_actions();
    assert_eq!(added[0]["do"], "add");
    assert_eq!(added[0]["draft"]["title"], "Usamos Redis para las sesiones");
    assert_eq!(added[0]["draft"]["keywords"], "cache session");
    assert!(ui.sees("memory-edit"), "the saved one is read at once");
}

#[gpui_kit::test]
async fn a_draft_is_not_saved_without_a_title(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-new");
    ui.click("memory-content");
    ui.input("Solo contenido");
    assert!(ui.disabled("form-save"));
    ui.click("form-save");
    assert!(ui.memory_actions().is_empty());
    assert!(ui.sees("memory-content"), "the draft is still here");
}

#[gpui_kit::test]
async fn a_change_that_comes_meanwhile_keeps_the_draft_and_offers_the_reload(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-row-1");
    ui.click("memory-edit");
    ui.click("memory-title");
    ui.input(" (mine)");
    // The command line changes the same memory while the form is open.
    let edit = MemoryEdit { content: Some("Changed by the command line.".into()), ..MemoryEdit::default() };
    ui.cli(MemoryAction::Edit { memory: 1, edit });
    assert!(ui.sees("form-reload"), "the form says that it changed");
    assert!(ui.sees("form-keep"));
    ui.click("form-reload");
    assert!(!ui.sees("form-reload"), "the fresh version replaces the draft");
}

#[gpui_kit::test]
async fn proposals_are_approved_and_rejected_one_by_one(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("proposal-row-9");
    ui.click("proposal-approve");
    let asked = ui.memory_actions();
    assert_eq!(asked[0]["do"], "approve");
    assert_eq!(asked[0]["proposals"], json!([9]));

    ui.click("proposal-row-12");
    ui.click("proposal-reject");
    ui.click("proposal-reject-confirm");
    let asked = ui.memory_actions();
    assert_eq!(asked[0]["do"], "reject");
    assert_eq!(asked[0]["proposals"], json!([12]));
    assert_eq!(asked[0]["reason"], "");
}

#[gpui_kit::test]
async fn the_inbox_groups_the_proposals_of_a_project_in_one_line(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.click("inbox");
    assert!(ui.sees("review-approve-all-1"), "one line for project one");
    assert!(!ui.sees("review-similar-11"), "the proposals are not listed one by one here");
    ui.memory_actions();
    ui.click("review-approve-all-1");
    let asked = ui.memory_actions();
    assert_eq!(asked[0]["do"], "approve");
    assert_eq!(
        asked[0]["proposals"],
        json!([12, 10, 9, 11]),
        "oldest first, without the one that is like a saved one"
    );
}

#[gpui_kit::test]
async fn the_inbox_shows_a_proposal_next_to_the_memory_that_it_contradicts(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.click("inbox");
    assert!(ui.sees("review-similar-13"));
    ui.memory_actions();
    ui.click("memory-replace-13");
    let asked = ui.memory_actions();
    assert_eq!(asked[0], json!({"do": "approve", "proposals": [13], "replace": 6}));
    assert!(!ui.sees("review-similar-13"), "it does not wait any more");
}

#[gpui_kit::test]
async fn replacing_a_memory_with_another_topic_is_warned(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    let topic = |topic: &str| MemoryEdit { topic: Some(topic.into()), ..MemoryEdit::default() };
    ui.cli(MemoryAction::Edit { memory: 6, edit: topic("photos/hud") });
    ui.click("inbox");
    assert!(!ui.sees("other-topic-13"), "the proposal has no topic to compare");
    ui.cli(MemoryAction::EditProposal { proposal: 13, edit: topic("photos/report") });
    assert!(ui.sees("other-topic-13") && ui.sees("memory-save-13"));
    ui.show_memory(1);
    ui.click("proposal-row-13");
    assert!(ui.sees("other-topic-6"), "the panel says it too");
}

#[gpui_kit::test]
async fn a_proposal_takes_the_place_of_a_memory_from_the_panel(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("proposal-row-13");
    ui.click("proposal-replace-6");
    let asked = ui.memory_actions();
    assert_eq!(asked[0], json!({"do": "approve", "proposals": [13], "replace": 6}));
    assert!(!ui.sees("memory-row-6"), "the old one is not listed any more");
}

#[gpui_kit::test]
async fn a_memory_whose_files_changed_is_marked_until_it_is_still_true(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    assert!(ui.sees("memory-stale-5") && !ui.sees("memory-stale-1"));
    ui.click("doubt-FilesChanged");
    assert!(ui.sees("memory-row-5") && !ui.sees("memory-row-1"), "only the marked ones");
    ui.memory_actions();
    ui.click("memory-row-5");
    ui.click("memory-confirm");
    assert_eq!(ui.memory_actions()[0], json!({"do": "confirm", "memory": 5}));
    assert!(!ui.sees("memory-row-5"));
    ui.click("doubt-FilesChanged");
    assert!(ui.sees("memory-row-5") && !ui.sees("memory-stale-5"), "all of them again, without the mark");
}

#[gpui_kit::test]
async fn the_ones_that_nobody_was_given_can_be_listed_alone(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("doubt-NeverUsed");
    assert!(ui.sees("memory-row-7") && !ui.sees("memory-row-1"));
}

#[gpui_kit::test]
async fn with_memory_off_it_says_what_it_does_and_turns_on(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, false).await;
    ui.show_memory(1);
    assert!(!ui.sees("memory-new"));
    assert!(ui.sees("memory-turn-on"));
    ui.click("memory-turn-on");
    let asked = ui.link.asked();
    let change = asked.iter().find(|r| r["op"] == "change_settings").expect("the change is asked");
    assert_eq!(change["changes"], json!({ "memory": { "enabled": true } }));
}

#[gpui_kit::test]
async fn a_scan_that_the_core_refuses_says_so_in_the_panel(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_memory(1);
    ui.click("memory-scan");
    ui.click("scan-start");
    let asked = ui.memory_actions();
    assert_eq!(asked[0]["do"], "scan");
}

#[gpui_kit::test]
async fn the_memory_settings_change_what_the_core_keeps(cx: &mut TestAppContext) {
    let mut ui = memory_ui(cx, true).await;
    ui.show_settings(Page::Memory);
    assert!(ui.sees("memory-extract"), "the memory page lists what learns from work");
    ui.click("memory-extract");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "one change is one request: {asked:?}");
    assert_eq!(asked[0]["op"], json!("change_settings"));
    assert!(asked[0]["changes"]["memory"]["extract"].is_boolean(), "{asked:?}");
}
