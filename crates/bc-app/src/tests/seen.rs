//! A turn that ended waits for the user only until they look at it. What asks
//! for something waits until it is answered.

use std::sync::atomic::Ordering;

use gpui_kit::VisualTestContext;

use super::sound::counted;
use super::*;

/// A session that ended its turn at `since`.
fn turn(id: &str, since: i64) -> Session {
    let mut session = session(id, 1, Activity::Waiting);
    session.live.since = since;
    session
}

/// As the core leaves it when the user looked at it.
fn looked(mut session: Session) -> Session {
    session.live.seen = true;
    session
}

fn seen(id: &str, since: i64) -> Value {
    json!({ "op": "seen", "session": id, "since": since })
}

#[gpui_kit::test]
async fn to_look_at_a_turn_that_ended_is_enough(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    ui.link.session(turn("b", 5));
    ui.settle();
    assert!(ui.link.asked().is_empty(), "another tab is the current one");
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    assert_eq!(ui.cx.delivered_system_notifications().len(), 1);

    ui.click("session-b");
    assert_eq!(ui.link.asked(), [seen("b", 5)]);
    // Before the core says so, and going back to it, it is not told again.
    ui.click("session-a");
    ui.click("session-b");
    assert!(ui.link.asked().is_empty());
    assert!(ui.cx.delivered_system_notifications().is_empty());

    ui.link.session(looked(turn("b", 5)));
    ui.settle();
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 0 waiting"));
    assert!(ui.link.asked().is_empty());

    // The next turn is a wait of its own.
    ui.click("session-a");
    ui.link.session(turn("b", 9));
    ui.settle();
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    assert_eq!(ui.cx.delivered_system_notifications().len(), 1);
    ui.click("session-b");
    assert_eq!(ui.link.asked(), [seen("b", 9)]);
}

#[gpui_kit::test]
async fn a_turn_that_ends_while_it_is_looked_at_rings_and_is_seen(cx: &mut TestAppContext) {
    let plays = counted(cx);
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    for (turns, since) in [(1, 5), (2, 9)] {
        ui.link.session(turn("a", since));
        ui.settle();
        assert_eq!(ui.link.asked(), [seen("a", since)]);
        ui.link.session(looked(turn("a", since)));
        ui.settle();
        assert_eq!(plays.load(Ordering::SeqCst), turns, "once for each turn");
    }
    assert!(ui.cx.delivered_system_notifications().is_empty());
}

#[gpui_kit::test]
async fn nobody_looks_at_a_window_that_is_not_active(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    VisualTestContext::from_window(ui.window, ui.cx).deactivate_window();
    ui.link.session(turn("a", 5));
    ui.settle();
    assert!(ui.link.asked().is_empty());
    assert_eq!(ui.cx.delivered_system_notifications().len(), 1);

    ui.act(|window, _| window.activate_window());
    ui.settle();
    assert_eq!(ui.link.asked(), [seen("a", 5)]);
    assert!(ui.cx.delivered_system_notifications().is_empty());
}

#[gpui_kit::test]
async fn what_asks_for_something_waits_until_it_is_answered(cx: &mut TestAppContext) {
    let mut asking = turn("dialog", 5);
    asking.live.asks = true;
    let mut ui = Ui::with(cx, vec![asks("a", true), asking]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    ui.click("session-dialog");
    assert!(ui.link.asked().is_empty());
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 2 waiting"));
}
