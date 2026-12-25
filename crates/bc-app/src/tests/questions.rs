//! A question over the terminal of the session that asked it, and the texts
//! of the inbox that can be selected.

use bc_proto::Change;
use gpui_kit::base::TextSelection;
use gpui_kit::{Pixels, Point, point};

use super::*;
use crate::model::tests::question;

/// A question of session `a` without options.
fn free(id: i64) -> Question {
    question(id, Some("a"), None)
}

impl Ui<'_> {
    fn ask(&mut self, question: Question) {
        self.link.change(Change::Question(question));
        self.settle();
    }

    /// A point inside an element, so far from its left edge.
    fn spot(&mut self, id: &'static str, from_left: f32) -> Point<Pixels> {
        let bounds = self.act(|window, _| window.find(element(window, id)).bounds());
        point(bounds.left() + bounds.size.width * from_left, bounds.center().y)
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        self.act(|window, cx| window.drag(from, to, cx));
    }

    fn selected(&mut self) -> String {
        self.act(TextSelection::selected_text)
    }

    fn checked(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.find(element(window, id)).selected().unwrap_or_default())
    }
}

#[gpui_kit::test]
async fn a_question_covers_the_session_that_asked_it(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1)]).await;
    ui.click("session-b");
    ui.ask(choice(1, false));
    assert!(!ui.sees("question-sheet"), "another session asked");
    assert_eq!(ui.tabs(), "[b]", "it does not take the user away");

    ui.click("session-a");
    assert!(ui.sees("question-sheet"));
    ui.click("answer-1");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "selected": [1] }))]);
    ui.link.change(Change::QuestionClosed(1));
    ui.settle();
    assert!(!ui.sees("question-sheet"));
    ui.input("z");
    assert_eq!(ui.link.typed(), "z", "the focus goes back to the terminal");
}

#[gpui_kit::test]
async fn what_was_being_typed_does_not_answer(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.input("x");
    assert_eq!(ui.link.typed(), "x");
    ui.ask(choice(1, false));
    ui.input("ls ");
    ui.press("enter");
    assert_eq!(ui.link.typed(), "", "the terminal is covered");
    assert!(ui.link.asked().is_empty());
    assert!(ui.sees("question-sheet"));
}

#[gpui_kit::test]
async fn a_dialog_that_closes_does_not_leave_the_focus_under_the_question(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    // Only an active window tells when the focus moves.
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    ui.press("cmd-k");
    ui.ask(choice(1, false));
    ui.press("escape");
    assert!(ui.sees("question-sheet"), "Escape was for the dialog");
    ui.input("z");
    assert_eq!(ui.link.typed(), "");
}

#[gpui_kit::test]
async fn a_question_can_wait_and_keeps_what_was_written(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.ask(free(1));
    assert!(!ui.sees("answer-question"), "the bar has no button under the question");
    let size = ui.terminal_size();
    ui.click("answer-text-1");
    ui.input("v2");
    ui.press("escape");
    assert!(!ui.sees("question-sheet") && ui.sees("answer-question"));
    assert_eq!(ui.terminal_size(), size, "its program does not have to draw again");
    ui.input("z");
    assert_eq!(ui.link.typed(), "z");
    assert!(ui.link.asked().is_empty());

    // It comes back ready to go on writing, and it does not come back alone.
    ui.link.session(idle("a", 1));
    ui.settle();
    assert!(!ui.sees("question-sheet"));
    ui.click("answer-question");
    assert_eq!(ui.tabs(), "[a]");
    ui.input("!");
    ui.press("enter");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "text": "v2!" }))]);
}

#[gpui_kit::test]
async fn the_button_and_the_dimmed_terminal_put_the_question_away(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.ask(choice(1, false));
    ui.click("hide-question");
    assert!(!ui.sees("question-sheet"));
    ui.click("answer-question");
    assert!(ui.sees("question-sheet"));
    let corner = ui.act(|window, _| window.find("question-dimmed").bounds()).bottom_left();
    ui.drag(corner + point(px(20.), px(-20.)), corner + point(px(20.), px(-20.)));
    assert!(!ui.sees("question-sheet"));
    assert!(ui.link.asked().is_empty());
}

#[gpui_kit::test]
async fn questions_are_answered_one_after_another(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.ask(free(1));
    ui.ask(free(2));
    assert!(ui.sees("answer-1") && !ui.sees("answer-2"));
    ui.click("answer-text-1");
    ui.link.change(Change::QuestionClosed(1));
    ui.settle();
    assert!(ui.sees("answer-2") && !ui.sees("answer-1"));
    ui.input("z");
    assert_eq!(ui.link.typed(), "", "the focus is still in the questions");
    // One that was put away does not hide the next one.
    ui.press("escape");
    assert!(!ui.sees("question-sheet"));
    ui.ask(free(3));
    assert!(ui.sees("answer-3"));
}

#[gpui_kit::test]
async fn only_a_session_that_runs_is_covered(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.ask(choice(1, false));
    assert!(ui.sees("question-sheet"));
    ui.link.session(ended("a"));
    ui.settle();
    assert!(!ui.sees("question-sheet") && ui.sees("resume"));
}

#[gpui_kit::test]
async fn a_question_in_front_is_not_notified_and_the_notice_of_another_opens_it(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    let shown = |ui: &mut Ui| ui.cx.shown_system_notifications().len();
    ui.ask(choice(1, false));
    assert_eq!(shown(&mut ui), 0);
    ui.press("escape");

    ui.click("session-b");
    ui.ask(choice(2, false));
    assert_eq!(shown(&mut ui), 1);
    ui.cx.update(|cx| Workspace::show_notified("question-2".into(), cx));
    ui.settle();
    assert_eq!(ui.tabs(), "[a] b");
    assert!(ui.sees("question-sheet"));
}

#[gpui_kit::test]
async fn to_select_the_text_of_an_option_does_not_choose_it(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.ask(choice(1, false));
    ui.click("inbox");
    assert!(ui.checked("option-1-1"));
    let (from, to) = (ui.spot("option-text-1-0", 0.01), ui.spot("option-text-1-0", 0.99));
    ui.drag(from, to);
    assert_eq!(ui.selected(), "red");
    assert!(ui.checked("option-1-1") && !ui.checked("option-1-0"));

    ui.click("option-text-1-2");
    assert!(ui.checked("option-1-2"), "a click still chooses");
}

#[gpui_kit::test]
async fn the_texts_of_the_inbox_can_be_copied(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![asks("a", true)]).await;
    ui.click("inbox");
    let row = ui.act(|window, _| window.find("wait-a").bounds());
    // The edge of the window's sidebar is right there.
    let inside = point(px(12.), px(4.));
    ui.drag(row.origin + inside, row.bottom_right() - inside);
    let selected = ui.selected();
    for text in ["Claude", "one", "Wants to use Bash", "ls"] {
        assert!(selected.contains(text), "{text} is not in {selected:?}");
    }
    ui.press("cmd-c");
    let copied = ui.act(|_, cx| cx.read_from_clipboard()).and_then(|item| item.text());
    assert_eq!(copied, Some(selected));
}

#[gpui_kit::test]
async fn a_long_question_scrolls_and_leaves_some_of_the_terminal(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.ask(Question { text: "One more paragraph.\n\n".repeat(100), ..free(1) });
    let bounds = |ui: &mut Ui, id| ui.act(|window, _| window.find(element(window, id)).bounds());
    let (sheet, dimmed) = (bounds(&mut ui, "question-sheet"), bounds(&mut ui, "question-dimmed"));
    assert!(sheet.size.height <= dimmed.size.height * 0.86, "{sheet:?} in {dimmed:?}");
    assert!(bounds(&mut ui, "answer-1").top() > sheet.bottom());
    let down = gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-20_000.)));
    ui.act(|window, cx| window.scroll("question-sheet", down, cx));
    assert!(bounds(&mut ui, "answer-1").bottom() <= sheet.bottom());
}
