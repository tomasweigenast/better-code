//! The review in a window of its own: where it opens, that it is one window
//! per review, what its keys do, and that it goes with its work.

use std::sync::Arc;

use bc_proto::{Before, Change, CheckState, Flow, NoteKind, Stage};
use gpui_kit::component::input::Escape;
use gpui_kit::{TestAppContext, WindowId};

use super::*;
use crate::menus::ClosePanel;
use crate::model::flow::tests::{check, file, flow, note, repo};
use crate::review_window;

/// Its changes are in two repositories, and it waits for an approval.
fn approval() -> Flow {
    let api = repo("api", vec![file("a", Before::No), file("old", Before::Yes)]);
    let mut review = check("review", CheckState::Failed);
    review.findings = vec![note(1, NoteKind::Nit), note(2, NoteKind::Risk)];
    let repos = vec![api, repo("web", vec![file("b", Before::No)])];
    Flow { checks: vec![review], repos, ..flow("a", Stage::Approval) }
}

/// A window whose settings say whether Review opens in its own window.
async fn with_setting(cx: &mut TestAppContext, review_window: bool) -> Ui<'_> {
    let link = Arc::new(Fake::default());
    let settings = bc_proto::Settings { review_window, ..Default::default() };
    let sessions = vec![session("a", 1, Activity::Waiting)];
    let projects = vec![project(1, "one", &["solo"]), project(2, "two", &["api", "web"])];
    *link.early.lock() = Some(Snapshot { projects, sessions, settings, ..Snapshot::default() });
    let mut ui = Ui::new(cx, link).await;
    ui.link.change(Change::Flow(Box::new(approval())));
    ui.settle();
    ui
}

impl Ui<'_> {
    fn windows(&mut self) -> Vec<WindowId> {
        self.cx.update(|cx| cx.windows().iter().map(|handle| handle.window_id()).collect())
    }

    /// Opens the review of the flow the way the inbox does.
    fn open_review_from_inbox(&mut self) {
        self.click("inbox");
        self.click("review-flow-a");
    }

    /// The window that shows the review, if there is one.
    fn review_window(&mut self) -> Option<gpui_kit::AnyWindowHandle> {
        self.cx.update(|cx| review_window::window_of(&"a".into(), cx))
    }
}

#[gpui_kit::test]
async fn review_opens_in_a_window_of_its_own_when_the_setting_is_on(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, true).await;
    let before = ui.windows().len();
    ui.open_review_from_inbox();
    assert_eq!(ui.windows().len(), before + 1, "one window more");
    assert_eq!(ui.tabs(), "[inbox]", "no tab of the review in the main window");
    assert!(ui.review_window().is_some(), "the window is the review of the work");
}

#[gpui_kit::test]
async fn review_opens_as_a_tab_when_the_setting_is_off(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, false).await;
    let before = ui.windows().len();
    ui.open_review_from_inbox();
    assert_eq!(ui.windows().len(), before, "no window of its own");
    assert_eq!(ui.tabs(), "inbox [review-a]");
}

#[gpui_kit::test]
async fn reviewing_again_brings_the_same_window_to_the_front(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, true).await;
    ui.open_review_from_inbox();
    let first = ui.review_window();
    let count = ui.windows().len();
    ui.cx.update(|cx| review_window::open("a".into(), cx));
    ui.settle();
    assert_eq!(ui.windows().len(), count, "no second window");
    assert_eq!(ui.review_window(), first, "the same one");
}

#[gpui_kit::test]
async fn the_window_closes_when_the_work_stops_waiting(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, true).await;
    ui.open_review_from_inbox();
    let count = ui.windows().len();
    ui.link.change(Change::Flow(Box::new(Flow { stage: Stage::Committing, revision: 8, ..approval() })));
    ui.settle();
    ui.link.change(Change::FlowClosed("a".into()));
    ui.settle();
    assert_eq!(ui.windows().len(), count - 1, "the window went with the work");
    assert!(ui.review_window().is_none());
}

#[gpui_kit::test]
async fn cmd_w_closes_the_review_window_and_keeps_the_tab_of_the_main_one(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, true).await;
    ui.open_review_from_inbox();
    let count = ui.windows().len();
    let window = ui.review_window().expect("the window");
    ui.cx.update_window(window, |_, window, cx| window.dispatch_action(Box::new(ClosePanel), cx)).unwrap();
    ui.settle();
    assert_eq!(ui.windows().len(), count - 1);
    assert_eq!(ui.tabs(), "[inbox]", "the main window did not lose its tab");
}

#[gpui_kit::test]
async fn escape_closes_the_review_window(cx: &mut TestAppContext) {
    let mut ui = with_setting(cx, true).await;
    ui.open_review_from_inbox();
    let count = ui.windows().len();
    let window = ui.review_window().expect("the window");
    ui.cx.update_window(window, |_, window, cx| window.dispatch_action(Box::new(Escape), cx)).unwrap();
    ui.settle();
    assert_eq!(ui.windows().len(), count - 1);
}
