//! A question of an agent and what the user answers to it.

use std::collections::BTreeSet;

use bc_proto::{Answer, Question, Request, render_answer};
use gpui_kit::base::TextSelection;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, Size, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};
use crate::names;
use crate::prose::prose;

pub struct QuestionForm {
    question: Question,
    selected: BTreeSet<usize>,
    /// Whether the answer is, or includes, something that was not offered.
    other: bool,
    other_text: Entity<InputState>,
    /// The answer to a question without options, or a comment about them.
    text: Entity<TextareaState>,
    commenting: bool,
    /// For where the question is all there is to look at.
    large: bool,
    /// Until the core closes the question.
    sending: bool,
    _subscriptions: Vec<Subscription>,
}

impl QuestionForm {
    pub fn new(question: Question, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let other_text = cx.new(|cx| InputState::new(window, cx).placeholder("Your own answer"));
        let hint = if question.choices.is_some() { "Anything the agent should know" } else { "Your answer" };
        let text = cx
            .new(|cx| TextareaState::new(window, cx).placeholder(hint).auto_grow(1, 8).submit_on_enter(true));
        let subscriptions = vec![
            cx.subscribe_in(&other_text, window, |this, _, event, window, cx| this.typed(event, window, cx)),
            cx.subscribe_in(&text, window, |this, _, event, window, cx| this.typed(event, window, cx)),
        ];
        Self {
            // What the agent recommends is one click away.
            selected: question.choices.iter().map(|c| c.recommended).collect(),
            question,
            other: false,
            other_text,
            text,
            commenting: false,
            large: false,
            sending: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    /// Puts the cursor where the answer is written, if it has to be written.
    pub fn focus_text(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let free = self.question.choices.is_none();
        if free {
            self.text.update(cx, |text, cx| text.focus(window, cx));
        }
        free
    }

    fn typed(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { shift: false, .. } => self.send(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        }
    }

    fn many(&self) -> bool {
        self.question.choices.as_ref().is_some_and(|c| c.many)
    }

    fn choose(&mut self, option: usize, cx: &mut Context<Self>) {
        if !self.many() {
            self.other = false;
            self.selected = BTreeSet::from([option]);
        } else if !self.selected.remove(&option) {
            self.selected.insert(option);
        }
        cx.notify();
    }

    fn choose_other(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.other = !(self.many() && self.other);
        if self.other {
            if !self.many() {
                self.selected.clear();
            }
            self.other_text.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn answer(&self, cx: &App) -> Answer {
        let other = if self.other { self.other_text.read(cx).value().to_string() } else { String::new() };
        let text = self.text.read(cx).value().to_string();
        Answer { selected: self.selected.iter().copied().collect(), other, text, ..Answer::default() }
    }

    fn is_complete(&self, cx: &App) -> bool {
        // An empty one that was asked for is a slip, even next to others.
        let other = !self.other || !self.other_text.read(cx).value().trim().is_empty();
        other && render_answer(self.question.choices.as_ref(), &self.answer(cx)).is_ok()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_complete(cx) {
            self.request(Request::Answer { question: self.question.id, answer: self.answer(cx) }, window, cx);
        }
    }

    fn request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.sending, true) {
            return;
        }
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = reply.await {
                // Fails when the form is gone: there is no button to enable.
                let _ = this.update_in(cx, |this, window, cx| {
                    this.sending = false;
                    show_error(&e, window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn render_options(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let choices = self.question.choices.as_ref()?;
        let id = self.question.id;
        let size = if self.large { Size::Large } else { Size::Medium };
        let options = choices.options.iter().enumerate().map(|(ix, option)| {
            let checked = self.selected.contains(&ix);
            let name = SharedString::from(format!("option-{id}-{ix}"));
            let choose = cx.listener(move |this, _: &bool, _, cx| this.choose(ix, cx));
            let control = if choices.many {
                let control = Checkbox::new(name).checked(checked).disabled(self.sending).with_size(size);
                control.accessibility_label(option.clone()).on_change(choose).into_any_element()
            } else {
                let control = Radio::new(name).checked(checked).disabled(self.sending).with_size(size);
                control.accessibility_label(option.clone()).on_change(choose).into_any_element()
            };
            // Next to the control and not in it: to select some of the text
            // must not choose the option.
            let text = div()
                .id(SharedString::from(format!("option-text-{id}-{ix}")))
                .test_support()
                .min_w_0()
                .when(self.sending, |text| text.text_color(cx.theme().muted_foreground))
                .when(!self.sending, |text| {
                    text.on_click(cx.listener(move |this, _, window, cx| {
                        if !TextSelection::has_selection(window, cx) {
                            this.choose(ix, cx);
                        }
                    }))
                })
                .child(names::selectable("text", option.clone(), &[], cx));
            h_flex()
                .gap_2()
                .items_start()
                .line_height(relative(1.25))
                .child(div().flex_shrink_0().mt(rems(0.05)).child(control))
                .child(text)
                .when(ix == choices.recommended, |row| {
                    row.child(Tag::secondary().small().flex_shrink_0().child("Recommended"))
                })
        });
        let name = SharedString::from(format!("other-{id}"));
        let choose = cx.listener(|this, _: &bool, window, cx| this.choose_other(window, cx));
        let label = "Something else";
        let other = if choices.many {
            let control = Checkbox::new(name).checked(self.other).disabled(self.sending).with_size(size);
            control.label(label).on_change(choose).into_any_element()
        } else {
            let control = Radio::new(name).checked(self.other).disabled(self.sending).with_size(size);
            control.label(label).on_change(choose).into_any_element()
        };
        let input = self.other.then(|| {
            let input = Input::new(&self.other_text)
                .id(SharedString::from(format!("other-text-{id}")))
                .aria_label("Your own answer");
            div().pl_6().child(input.when(!self.large, Sizable::small).disabled(self.sending))
        });
        Some(
            v_flex()
                .gap_2()
                .when(self.large, |all| all.gap_3())
                .children(options)
                .child(other)
                .children(input),
        )
    }
}

impl Render for QuestionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.question.id;
        let named = |name: &str| SharedString::from(format!("{name}-{id}"));
        let free = self.question.choices.is_none();
        let options = self.render_options(cx);
        let text = (free || self.commenting).then(|| {
            let label = if free { "Your answer" } else { "Comment" };
            let text = Textarea::new(&self.text).aria_label(label).disabled(self.sending);
            div().id(named("answer-text")).test_support().child(text)
        });
        let answer = Button::new(named("answer"))
            .primary()
            .label("Answer")
            .loading(self.sending)
            .disabled(self.sending || !self.is_complete(cx))
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        let comment = Button::new(named("comment")).ghost().label("Add a comment").on_click(cx.listener(
            |this, _, window, cx| {
                this.commenting = true;
                this.text.update(cx, |text, cx| text.focus(window, cx));
                cx.notify();
            },
        ));
        let dismiss = Button::new(named("dismiss"))
            .ghost()
            .label("Dismiss")
            .tooltip("The agent goes on without an answer")
            .disabled(self.sending)
            .on_click(cx.listener(|this, _, window, cx| {
                this.request(Request::DismissQuestion { question: this.question.id }, window, cx);
            }));
        let button = |button: Button| button.when(!self.large, Sizable::small);
        let (answer, comment, dismiss) = (button(answer), button(comment), button(dismiss));
        v_flex()
            .gap_3()
            .text_sm()
            .when(self.large, |form| form.gap_4().text_base())
            .child(prose(named("question"), self.question.text.clone()))
            .children(options)
            .children(text)
            .child(
                h_flex()
                    .gap_2()
                    .child(answer)
                    .when(!free && !self.commenting, |row| row.child(comment.disabled(self.sending)))
                    .child(dismiss),
            )
    }
}
