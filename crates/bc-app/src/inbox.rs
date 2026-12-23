//! What waits for the user, across all projects.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bc_proto::{Agent, Flow, PermissionAnswer, QuestionId, Request, Session, Stage, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};
use crate::flow_view::{button, checks_row, go_to, review_button, stopped_buttons};
use crate::menus::{flow_menu, hand_over_menu};
use crate::model::{self, Wait, WaitKey};
use crate::motion::{self, Rows};
use crate::prose::prose;
use crate::question_form::QuestionForm;
use crate::state_icon::{agent_icon, stage_icon, state_icon};
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "inbox";

pub struct InboxPanel {
    core: Entity<Core>,
    focus: FocusHandle,
    /// The dialogs answered here that the core still reports, by the time
    /// they appeared: a second answer would go to something else.
    answered: HashSet<WaitKey>,
    rows: Rows<Wait>,
    /// What is being answered to every question.
    forms: HashMap<QuestionId, Entity<QuestionForm>>,
    /// Whether `rows` was ever filled: what is there from the start does not move.
    filled: bool,
    _subscriptions: Vec<Subscription>,
}

impl InboxPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.observe(&core, |this, core, cx| {
                let waits = model::wait_keys(&model::inbox(&core.read(cx).snapshot));
                this.answered.retain(|wait| waits.contains(wait));
                cx.notify();
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        Self {
            core,
            focus,
            answered: HashSet::new(),
            rows: Rows::default(),
            forms: HashMap::new(),
            filled: false,
            _subscriptions: subscriptions,
        }
    }

    fn answer(
        &mut self,
        wait: WaitKey,
        answer: PermissionAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.answered.insert(wait.clone()) {
            return;
        }
        let reply = Core::request(Request::AnswerPermission { session: wait.0.clone(), answer }, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = reply.await {
                // Fails when the panel was closed: there is no button to enable.
                let _ = this.update_in(cx, |this, window, cx| {
                    this.answered.remove(&wait);
                    show_error(&e, window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// The body and the buttons of a session that waits.
    fn render_session(&self, session: &Session, id: &str, leaving: bool, cx: &mut Context<Self>) -> Div {
        let wait = (session.id.clone(), session.live.since);
        let answered = leaving || self.answered.contains(&wait);
        let mut actions = h_flex().gap_2();
        if let Some(permission) = &session.live.permission {
            let answer = |button: Button, answer: PermissionAnswer| {
                let wait = wait.clone();
                button.disabled(answered).on_click(
                    cx.listener(move |this, _, window, cx| this.answer(wait.clone(), answer, window, cx)),
                )
            };
            actions = actions
                .child(answer(button("allow", id, "Allow").primary(), PermissionAnswer::Allow))
                .when(permission.can_remember, |row| {
                    let always = button("always", id, "Always allow");
                    row.child(answer(always, PermissionAnswer::AllowAlways))
                })
                .child(answer(button("deny", id, "Deny"), PermissionAnswer::Deny));
        }
        let open = button("open", id, "Go to session").when(session.live.permission.is_some(), |b| b.ghost());
        let actions = actions.child(open.on_click(go_to(session.id.clone())));
        let body = match &session.live.permission {
            Some(permission) => v_flex()
                .gap_1()
                .child(div().text_sm().child(format!("Wants to use {}", permission.tool)))
                .when(!permission.summary.trim().is_empty(), |body| {
                    body.child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().muted)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_sm()
                            .line_clamp(8)
                            .child(permission.summary.trim().to_owned()),
                    )
                }),
            None => {
                let message = Wait::Session(session.clone()).message();
                let name = SharedString::from(format!("message-{id}"));
                div().text_sm().child(prose(name, message).max_lines(8))
            }
        };
        v_flex().gap_3().child(body).child(actions)
    }

    fn render_agent(&self, agent: &Agent, id: &str, leaving: bool) -> Div {
        let (switch, stop, open) = (agent.id.clone(), agent.id.clone(), agent.id.clone());
        let actions = h_flex()
            .gap_2()
            .child(
                button("switch", id, "Hand over to")
                    .primary()
                    .disabled(leaving)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, window, cx| hand_over_menu(menu, &switch, window, cx)),
            )
            .child(button("stop", id, "Stop").disabled(leaving).on_click(move |_, window, cx| {
                Core::send(Request::StopAgent { agent: stop.clone() }, window, cx);
            }))
            .child(button("open", id, "See what it did").ghost().on_click(move |_, window, cx| {
                let id = open.clone();
                Workspace::defer(window, cx, move |w, window, cx| w.open_agent(&id, window, cx));
            }));
        let problem = model::agent_problem(agent).unwrap_or_default();
        v_flex().gap_3().child(div().text_sm().child(problem)).child(actions)
    }

    /// A task whose session stopped, or whose changes wait for approval: the
    /// approval itself has its own tab.
    fn render_flow(&self, flow: &Flow, id: &str, leaving: bool, cx: &App) -> Div {
        let core = self.core.read(cx);
        let muted = cx.theme().muted_foreground;
        let session = core.snapshot.session(&flow.session);
        let approval = flow.stage == Stage::Approval;
        let mut facts = vec![];
        if approval {
            facts.push(model::flow::changes(&flow.repos));
            facts.push(model::flow::checks_result(&flow.checks));
            facts.extend(
                Some(model::flow::risks(flow)).filter(|n| *n > 0).map(|n| model::flow::count(n, "risk")),
            );
        }
        let said = match approval {
            true => flow.summary.clone(),
            false => session.and_then(|s| s.live.message.clone()),
        };
        let what = match approval {
            true => flow.reason.clone(),
            false => Some(format!("{}.", model::flow::stage_sentence(flow))),
        };
        let what = what.map(|what| {
            let color = cx.theme().warning;
            h_flex()
                .items_start()
                .gap_2()
                .text_sm()
                .child(Icon::new(IconName::TriangleAlert).small().text_color(color).mt(rems(0.2)))
                .child(div().flex_1().min_w_0().child(what))
        });
        let said = said.filter(|text| !text.trim().is_empty()).map(|text| {
            let name = SharedString::from(format!("said-{id}"));
            div().text_sm().child(prose(name, text).max_lines(6))
        });
        let mut actions = h_flex().gap_2();
        if approval {
            actions = actions.child(review_button(flow, id).disabled(leaving));
        } else {
            actions = actions
                .children(stopped_buttons(flow, id, cx).map(|b| if leaving { b.disabled(true) } else { b }));
        }
        let menu_id = flow.session.clone();
        let actions = actions
            .child(button("open", id, "Go to session").ghost().on_click(go_to(flow.session.clone())))
            .child(
                Button::new(SharedString::from(format!("flow-menu-{id}")))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("More")
                    .dropdown_menu(move |menu, _, cx| flow_menu(menu, &menu_id, cx)),
            );
        let facts = (!facts.is_empty()).then(|| div().text_xs().text_color(muted).child(facts.join(" · ")));
        v_flex()
            .gap_3()
            .children(what)
            .children(said)
            .child(
                v_flex().gap_1().children(facts).children(checks_row(flow, id, cx).map(|row| row.ml_neg_1())),
            )
            .child(actions)
    }

    fn render_row(&self, wait: &Wait, leaving: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let (id, since) = wait.key();
        // One that leaves may be next to a new one of the same session.
        let id = if leaving { format!("{id}-{since}-leaving") } else { id };
        let snapshot = &self.core.read(cx).snapshot;
        let title = wait.title(snapshot);
        let folder = match wait {
            Wait::Session(session) => Some(session.folder),
            _ => wait.session().and_then(|id| snapshot.session(id)).map(|s| s.folder),
        };
        let place = snapshot.project(wait.project()).map_or_else(String::new, |p| {
            match p.folders.iter().find(|f| Some(f.id) == folder).filter(|_| p.folders.len() > 1) {
                Some(folder) => format!("{} · {}", p.name, folder.alias),
                None => p.name.clone(),
            }
        });
        let icon = match wait {
            Wait::Session(session) => state_icon(session, snapshot.flow(&session.id), cx),
            Wait::Agent(agent) => agent_icon(agent, cx).into_any_element(),
            Wait::Flow(flow) => stage_icon(flow.stage, cx).into_any_element(),
            Wait::Question(_) => Icon::new(IconName::CircleQuestionMark)
                .small()
                .text_color(cx.theme().warning)
                .into_any_element(),
        };
        let behind = match wait {
            Wait::Question(question) => question.session.clone(),
            _ => None,
        };
        let body = match wait {
            Wait::Session(session) => self.render_session(session, &id, leaving, cx).into_any_element(),
            Wait::Agent(agent) => self.render_agent(agent, &id, leaving).into_any_element(),
            Wait::Flow(flow) => self.render_flow(flow, &id, leaving, cx).into_any_element(),
            Wait::Question(question) => {
                let form = self.forms.get(&question.id).cloned();
                let cover = leaving.then(|| div().absolute().inset_0().occlude());
                div().relative().children(form).children(cover).into_any_element()
            }
        };
        h_flex()
            .id(SharedString::from(format!("wait-{id}")))
            .test_support()
            .items_start()
            .gap_3()
            .px_4()
            .py_4()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().mt(rems(0.2)).flex_shrink_0().child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .max_w(rems(48.))
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(div().flex_shrink_0().text_color(muted).child(place))
                            .child(div().flex_1())
                            .when_some(behind, |row, session| {
                                let open = button("open", &id, "Go to session").xsmall().ghost();
                                row.child(open.on_click(go_to(session)))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(model::ago(now(), since)),
                            ),
                    )
                    .child(body),
            )
    }
}

impl BasePanel for InboxPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
}

impl Panel for InboxPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .text_sm()
            .child(Icon::new(IconName::Inbox).small().text_color(cx.theme().muted_foreground))
            .child("Inbox")
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for InboxPanel {}

impl Focusable for InboxPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for InboxPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let waiting = model::inbox(&self.core.read(cx).snapshot);
        for wait in &waiting {
            if let Wait::Question(question) = wait
                && !self.forms.contains_key(&question.id)
            {
                let form = cx.new(|cx| QuestionForm::new(question.clone(), window, cx));
                self.forms.insert(question.id, form);
            }
        }
        let time = if self.filled { duration } else { Duration::ZERO };
        // By time too: a second question must not take the place of the first
        // one right under the pointer.
        self.rows.set(waiting, Wait::key, now, time);
        let shown: HashSet<_> = self.rows.iter(now, duration).map(|(wait, ..)| wait.key().0).collect();
        self.forms.retain(|id, _| shown.contains(&format!("question-{id}")));
        self.filled = true;
        if self.rows.is_moving() {
            window.request_animation_frame();
        }
        let mut rows = vec![];
        for (wait, progress, leaving) in self.rows.iter(now, duration) {
            let (id, since) = wait.key();
            let id = SharedString::from(format!("row-{id}-{since}"));
            rows.push(motion::reveal(id, progress, self.render_row(wait, leaving, cx)));
        }
        let list = if rows.is_empty() {
            let empty = Empty::new().size_full().header(
                EmptyHeader::new()
                    .media(
                        EmptyMedia::new()
                            .with_variant(EmptyMediaVariant::Icon)
                            .child(Icon::new(IconName::Inbox)),
                    )
                    .title(EmptyTitle::new().child("Nothing waits for you"))
                    .description(
                        EmptyDescription::new()
                            .child("Questions, permissions, changes to approve and sessions that end their turn show up here."),
                    ),
            );
            motion::fade_in("empty", empty, cx).into_any_element()
        } else {
            v_flex().size_full().overflow_y_scrollbar().children(rows).into_any_element()
        };
        div().size_full().track_focus(&self.focus).bg(cx.theme().background).child(list)
    }
}
