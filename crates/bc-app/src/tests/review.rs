//! The review of the changes that waits for approval: what draws it, and what
//! a scroll of it builds.

use bc_proto::{AgentStatus, Before, CheckState, Flow, NoteKind, Stage};

use super::*;
use crate::model::flow::tests::{check, file, flow, note, repo};
use crate::model::tests::agent;
use crate::review_panel::ReviewPanel;

/// `files` changed files, as a real review has, and a task and a summary that
/// are long enough to scroll.
fn approval(files: usize) -> Flow {
    let files = (0..files)
        .map(|i| {
            let before = if i % 4 == 0 { Before::Yes } else { Before::No };
            file(&format!("crates/app/src/module_{i}/file_{i}.rs"), before)
        })
        .collect();
    let mut review = check("review", CheckState::Failed);
    review.findings = vec![note(1, NoteKind::Risk), note(2, NoteKind::Nit)];
    let text = "Fix the **login** flow.\n\nIt must keep the session.\n\n".repeat(12);
    Flow {
        task: Some(text.clone()),
        summary: Some(text),
        checks: vec![review],
        repos: vec![repo("api", files)],
        ..flow("a", Stage::Approval)
    }
}

impl Ui<'_> {
    /// How many times the panel was drawn, and how many of its rows were built.
    fn review_counts(&mut self) -> (usize, usize) {
        let workspace = self.workspace.clone();
        self.cx.update(|cx| {
            let current = workspace.read(cx).current(cx).unwrap();
            let panel = workspace.read(cx).panel::<ReviewPanel>(current, cx).unwrap();
            (panel.read(cx).draws, panel.read(cx).rows_built)
        })
    }

    fn review_rows(&mut self) -> usize {
        let workspace = self.workspace.clone();
        self.cx.update(|cx| {
            let current = workspace.read(cx).current(cx).unwrap();
            workspace.read(cx).panel::<ReviewPanel>(current, cx).unwrap().read(cx).rows_total()
        })
    }

    /// Applies a change of the core and draws the frame after it the way the app
    /// does. `settle` refreshes the window, which draws everything again, so it
    /// is not used here: a view that did not change must be kept.
    fn core_event(&mut self, change: Change) {
        self.link.change(change);
        self.cx.run_until_parked();
        self.cx.update_window(self.window, |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        self.cx.run_until_parked();
    }
}

async fn reviewing(cx: &mut TestAppContext, files: usize) -> Ui<'_> {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Waiting)]).await;
    ui.link.change(Change::Flow(Box::new(approval(files))));
    ui.settle();
    ui.click("inbox");
    ui.click("review-flow-a");
    ui
}

#[gpui_kit::test]
async fn an_unrelated_core_event_does_not_draw_the_review(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx, 40).await;
    let (drawn, _) = ui.review_counts();
    ui.core_event(Change::Agent(Box::new(agent("other", None, AgentStatus::Running))));
    ui.core_event(Change::Session(Box::new(idle("b", 1))));
    assert_eq!(ui.review_counts().0, drawn, "work of others does not draw the review");
}

#[gpui_kit::test]
async fn the_same_approval_again_does_not_draw_the_review(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx, 40).await;
    let (drawn, _) = ui.review_counts();
    ui.core_event(Change::Flow(Box::new(approval(40))));
    assert_eq!(ui.review_counts().0, drawn);
}

#[gpui_kit::test]
async fn a_related_core_event_draws_the_review_and_shows_it(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx, 40).await;
    let (drawn, _) = ui.review_counts();
    let mut changed = approval(40);
    changed.reason = Some("The tests fail".into());
    ui.core_event(Change::Flow(Box::new(changed)));
    assert!(ui.review_counts().0 > drawn, "the review is drawn again");
    assert_eq!(ui.label("reason").as_deref(), Some("The tests fail"));
}

#[gpui_kit::test]
async fn a_scroll_builds_only_a_few_of_the_rows(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx, 160).await;
    ui.wheel_over("review-body", 60.);
    let total = ui.review_rows();
    assert!(total > 150, "the changes are many: {total} rows");
    let (_, before) = ui.review_counts();
    for _ in 0..5 {
        ui.wheel_over("review-body", 40.);
    }
    let (_, after) = ui.review_counts();
    let per_wheel = (after - before) / 5;
    assert!(per_wheel * 3 < total, "{per_wheel} rows built per scroll of {total}");
}

#[gpui_kit::test]
async fn the_last_file_can_be_reached_and_opened(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx, 160).await;
    let last = "file-api-crates/app/src/module_159/file_159.rs";
    ui.scroll_until_drawn("review-body", last);
    ui.click(last);
    assert!(ui.sees("diff-pane"), "the diff of the last file opens");
}
