//! The sound of a new wait: once for each batch of new waits, also when they
//! are being looked at, and never for the ones that were there before.

use std::sync::atomic::{AtomicUsize, Ordering};

use bc_proto::{Change, Settings, Snapshot};

use super::*;
use crate::model::tests::question;
use crate::sound::Alert;

/// An alert that counts the sounds.
pub(super) fn counted(cx: &mut TestAppContext) -> Arc<AtomicUsize> {
    let plays = Arc::new(AtomicUsize::new(0));
    let counter = plays.clone();
    cx.update(|cx| {
        cx.set_global(Alert(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        })));
    });
    plays
}

#[gpui_kit::test]
async fn a_new_wait_rings_even_when_it_is_being_looked_at(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.snapshot(vec![]);
    assert_eq!(plays.load(Ordering::SeqCst), 0);

    // The inbox is the tab in front: the user sees the question arrive.
    ui.click("inbox");
    ui.link.change(Change::Question(question(1, None, None)));
    ui.settle();
    assert!(ui.sees("wait-question-1"));
    assert_eq!(plays.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn a_batch_of_new_waits_rings_once(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.snapshot(vec![]);
    let questions = vec![question(1, None, None), question(2, None, None)];
    ui.link.update(Update::Snapshot(Snapshot { questions, ..Snapshot::default() }));
    ui.settle();
    assert_eq!(plays.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn the_waits_there_when_the_app_opens_do_not_ring(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let link = Arc::new(Fake::default());
    *link.early.lock() = Some(Snapshot { questions: vec![question(1, None, None)], ..Snapshot::default() });
    let mut ui = Ui::new(cx, link).await;
    assert_eq!(plays.load(Ordering::SeqCst), 0);

    // A reconnect with the same waits is no news either.
    ui.link.update(Update::Snapshot(Snapshot {
        questions: vec![question(1, None, None)],
        ..Snapshot::default()
    }));
    ui.settle();
    assert_eq!(plays.load(Ordering::SeqCst), 0);
}

#[gpui_kit::test]
async fn a_wait_that_goes_away_does_not_ring(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.snapshot(vec![]);
    ui.link.change(Change::Question(question(1, None, None)));
    ui.settle();
    assert_eq!(plays.load(Ordering::SeqCst), 1);
    ui.link.change(Change::QuestionClosed(1));
    ui.settle();
    assert_eq!(plays.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
async fn nothing_rings_when_the_sound_is_off(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let mut ui = Ui::new(cx, Arc::default()).await;
    let settings = Settings { sound: false, ..Settings::default() };
    ui.link.update(Update::Snapshot(Snapshot { settings, ..Snapshot::default() }));
    ui.settle();
    ui.link.change(Change::Question(question(1, None, None)));
    ui.settle();
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    assert_eq!(plays.load(Ordering::SeqCst), 0);
}

#[gpui_kit::test]
async fn without_an_alert_nothing_plays(cx: &mut TestAppContext) {
    // The tests and the demo have no alert unless they put one.
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.snapshot(vec![]);
    ui.link.change(Change::Question(question(1, None, None)));
    ui.settle();
    ui.click("inbox");
    assert!(ui.sees("wait-question-1"));
}
