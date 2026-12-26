//! What waits for the user, across all projects.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use bc_proto::{
    Agent, Flow, MemoryAction, Origin, PermissionAnswer, Plan, PlanRef, PlanStatus, Project, ProjectId,
    Proposal, ProposalId, QuestionId, Reply, Request, Session, Stage, now,
};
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
use crate::flow_view::{
    approval_buttons, button, checks_row, go_to, go_to_owner, go_to_stage, named, stopped_buttons,
};
use crate::memory_panel::similar;
use crate::menus::{flow_menu, hand_over_menu};
use crate::model::{self, Wait, WaitKey};
use crate::motion::{self, Rows};
use crate::names;
use crate::prose::prose;
use crate::question_form::QuestionForm;
use crate::state_icon::{agent_icon, plan_icon, stage_icon, state_icon};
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
    /// What waits in the memory of each project, and at which revision of it.
    proposals: HashMap<ProjectId, (u64, Vec<Proposal>)>,
    /// The proposals decided here that the core still has.
    decided: HashSet<ProposalId>,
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
                this.load_proposals(cx);
                cx.notify();
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let mut this = Self {
            core,
            focus,
            answered: HashSet::new(),
            rows: Rows::default(),
            forms: HashMap::new(),
            proposals: HashMap::new(),
            decided: HashSet::new(),
            filled: false,
            _subscriptions: subscriptions,
        };
        this.load_proposals(cx);
        this
    }

    /// Asks for the proposals of the projects whose memory changed.
    fn load_proposals(&mut self, cx: &mut Context<Self>) {
        let snapshot = &self.core.read(cx).snapshot;
        let waiting = snapshot.memory.iter().filter(|memory| memory.pending > 0);
        let waiting: Vec<_> = waiting
            .filter_map(|memory| Some((snapshot.project(memory.project)?.clone(), memory.revision)))
            .collect();
        self.proposals.retain(|id, _| waiting.iter().any(|(project, _)| project.id == *id));
        for (project, revision) in waiting {
            if self.proposals.get(&project.id).is_some_and(|(known, _)| *known == revision) {
                continue;
            }
            // The old ones stay until the answer comes.
            self.proposals.entry(project.id).or_default().0 = revision;
            let origin = model::memory::origin(&project);
            let reply = Core::request(Request::Memory { origin, action: MemoryAction::Pending }, cx);
            cx.spawn(async move |this, cx| {
                let reply = reply.await;
                // Fails when the panel was closed.
                let _ = this.update(cx, |this, cx| {
                    let Some(known) = this.proposals.get_mut(&project.id) else { return };
                    // A newer request has the answer that counts.
                    if known.0 == revision
                        && let Ok(Reply::Proposals(proposals)) = reply
                    {
                        known.1 = proposals;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Sends what the user decided about some proposals: once, unless it fails.
    fn decide(
        &mut self,
        project: &Project,
        proposals: Vec<ProposalId>,
        action: MemoryAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.decided.extend(&proposals);
        let request = Request::Memory { origin: model::memory::origin(project), action };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = reply.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.decided.retain(|id| !proposals.contains(id));
                    show_error(&e, window, cx);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Sends what the user decided about a wait: once, unless it fails.
    fn answer(&mut self, wait: WaitKey, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if !self.answered.insert(wait.clone()) {
            return;
        }
        let reply = Core::request(request, cx);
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
            let asked = permission.id;
            let answer = |button: Button, answer: PermissionAnswer| {
                let wait = wait.clone();
                button.disabled(answered).on_click(cx.listener(move |this, _, window, cx| {
                    let request =
                        Request::AnswerPermission { session: wait.0.clone(), permission: asked, answer };
                    this.answer(wait.clone(), request, window, cx);
                }))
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
                .child(div().text_sm().child(names::selectable(
                    "tool",
                    format!("Wants to use {}", permission.tool),
                    &[],
                    cx,
                )))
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
                            .child(names::selectable(
                                "command",
                                permission.summary.trim().to_owned(),
                                &[],
                                cx,
                            )),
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

    fn render_agent(&self, agent: &Agent, id: &str, leaving: bool, cx: &App) -> Div {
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
        let problem = names::selectable("problem", problem, &[], cx);
        v_flex().gap_3().child(div().text_sm().child(problem)).child(actions)
    }

    /// A task whose session stopped, or whose changes wait for approval: the
    /// approval itself has its own tab.
    fn render_flow(&self, flow: &Flow, id: &str, leaving: bool, cx: &App) -> Div {
        let core = self.core.read(cx);
        let muted = cx.theme().muted_foreground;
        let session = flow.session.as_ref().and_then(|id| core.snapshot.session(id));
        let approval = flow.stage == Stage::Approval;
        let mut facts = vec![];
        if approval {
            facts.push(model::flow::changes(&flow.repos));
            facts.push(model::flow::checks_result(&flow.checks));
            let count = |n: usize, what| (n > 0).then(|| model::flow::count(n, what));
            facts.extend(count(model::flow::risks(flow), "risk"));
            facts.extend(count(flow.dismissed.len(), "dismissed risk"));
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
                .child(div().flex_1().min_w_0().child(names::selectable(
                    "what",
                    what,
                    &names::of_changes(&flow.repos),
                    cx,
                )))
        });
        let said = said.filter(|text| !text.trim().is_empty()).map(|text| {
            let name = SharedString::from(format!("said-{id}"));
            div().text_sm().child(prose(name, text).max_lines(6))
        });
        let buttons = match approval {
            true => approval_buttons(flow, id, cx),
            false => stopped_buttons(flow, id, cx).into(),
        };
        let buttons = buttons.into_iter().map(|b| if leaving { b.disabled(true) } else { b });
        let actions = h_flex().gap_2().children(buttons);
        let menu_id = flow.id.clone();
        let actions = actions
            .children(go_to_owner(named("open", id), flow.session.as_ref(), flow.plan.as_ref(), cx))
            .child(
                Button::new(SharedString::from(format!("flow-menu-{id}")))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("More")
                    .dropdown_menu(move |menu, _, cx| flow_menu(menu, &menu_id, cx)),
            );
        let facts = (!facts.is_empty()).then(|| {
            div().text_xs().text_color(muted).child(names::selectable(
                "facts",
                facts.join(" · "),
                &names::of_changes(&flow.repos),
                cx,
            ))
        });
        v_flex()
            .gap_3()
            .children(what)
            .children(said)
            .child(
                v_flex().gap_1().children(facts).children(checks_row(flow, id, cx).map(|row| row.ml_neg_1())),
            )
            .child(actions)
    }

    /// One that has to be started, or that can't go on by itself.
    fn render_plan(&self, plan: &Plan, id: &str, leaving: bool, cx: &mut Context<Self>) -> Div {
        let wait = Wait::Plan(plan.clone().into());
        let (key, message) = (wait.key(), wait.message());
        let work = wait.plan(&self.core.read(cx).snapshot);
        let work = work.unwrap_or_else(|| PlanRef { plan: plan.id.clone(), stage: None });
        let (label, request) = match plan.status {
            PlanStatus::Draft => {
                ("Start", Some(Request::StartPlan { origin: Origin::default(), plan: plan.id.clone() }))
            }
            // Of several stages, the user chooses in the plan.
            PlanStatus::Running if work.stage.is_none() => ("", None),
            _ => {
                let (origin, plan, stage) = (Origin::default(), plan.id.clone(), work.stage.clone());
                ("Try again", Some(Request::RetryPlan { origin, plan, stage }))
            }
        };
        let answered = leaving || self.answered.contains(&key);
        let send = request.map(|request| {
            button("go-on", id, label).primary().disabled(answered).on_click(
                cx.listener(move |this, _, window, cx| this.answer(key.clone(), request.clone(), window, cx)),
            )
        });
        let open = button("open", id, "Go to plan").on_click(go_to_stage(work));
        let open = if send.is_some() { open.ghost() } else { open };
        let about = (plan.status == PlanStatus::Draft && !plan.spec.description.is_empty()).then(|| {
            let name = SharedString::from(format!("about-{id}"));
            div().text_sm().child(prose(name, plan.spec.description.clone()).max_lines(6))
        });
        v_flex()
            .gap_3()
            .children(about)
            .child(div().text_sm().line_clamp(8).child(names::selectable(
                "message",
                message,
                &names::of_plan(plan),
                cx,
            )))
            .child(h_flex().gap_2().children(send).child(open))
    }

    fn render_row(&self, wait: &Wait, leaving: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let (id, since) = wait.key();
        // One that leaves may be next to a new one of the same session.
        let id = if leaving { format!("{id}-{since}-leaving") } else { id };
        let snapshot = &self.core.read(cx).snapshot;
        let title = names::selectable("title", wait.title(snapshot), &[], cx);
        let folder_id = match wait {
            Wait::Session(session) => Some(session.folder),
            _ => wait.session().and_then(|id| snapshot.session(id)).map(|s| s.folder),
        };
        let of_plan = wait.plan(snapshot).filter(|_| !matches!(wait, Wait::Plan(_)));
        let of_plan = of_plan.and_then(|of| snapshot.plan(&of.plan)).map(|plan| plan.label().to_owned());
        let project = snapshot.project(wait.project());
        let folder = project.filter(|p| p.folders.len() > 1);
        let folder = folder.and_then(|p| p.folders.iter().find(|f| Some(f.id) == folder_id));
        let names = [project.map(|p| &*p.name), folder.map(|f| &*f.alias)];
        let names: Vec<_> = names.into_iter().flatten().collect();
        let place: Vec<_> = names.iter().copied().chain(of_plan.as_deref()).collect();
        let place = names::selectable("place", place.join(" · "), &names, cx);
        let icon = match wait {
            Wait::Session(session) => state_icon(session, snapshot.session_flow(&session.id), cx),
            Wait::Agent(agent) => agent_icon(agent, cx).into_any_element(),
            Wait::Flow(flow) => stage_icon(flow.stage, cx).into_any_element(),
            Wait::Plan(plan) => plan_icon(plan, snapshot, cx).into_any_element(),
            Wait::Question(_) => Icon::new(IconName::CircleQuestionMark)
                .small()
                .text_color(cx.theme().warning)
                .into_any_element(),
        };
        let work = wait.plan(snapshot);
        let behind = matches!(wait, Wait::Question(_))
            .then(|| go_to_owner(named("open", &id), wait.session(), work.as_ref(), cx))
            .flatten();
        let body = match wait {
            Wait::Session(session) => self.render_session(session, &id, leaving, cx).into_any_element(),
            Wait::Agent(agent) => self.render_agent(agent, &id, leaving, cx).into_any_element(),
            Wait::Flow(flow) => self.render_flow(flow, &id, leaving, cx).into_any_element(),
            Wait::Plan(plan) => self.render_plan(plan, &id, leaving, cx).into_any_element(),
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
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(Icon::new(IconName::Folder).xsmall())
                                    .child(place),
                            )
                            .child(div().flex_1())
                            .children(behind.map(Sizable::xsmall))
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
        self.forms.retain(|id, _| shown.contains(&model::question_key(*id)));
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
        let reviews = self.render_reviews(cx);
        // The memories to review are something, too.
        let list = if rows.is_empty() && reviews.is_empty() {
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
                            .child("Questions, permissions, changes to approve, plans to start and sessions that end their turn show up here."),
                    ),
            );
            motion::fade_in("empty", empty, cx).into_any_element()
        } else {
            v_flex().size_full().overflow_y_scrollbar().children(reviews).children(rows).into_any_element()
        };
        div().size_full().track_focus(&self.focus).bg(cx.theme().background).child(list)
    }
}

impl InboxPanel {
    /// One line per project whose memory has proposals to review. They do not
    /// wait like a question: they are grouped. Only the ones that are like
    /// something saved are here one by one, next to it.
    fn render_reviews(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let snapshot = &self.core.read(cx).snapshot;
        let groups: Vec<_> = snapshot
            .memory
            .iter()
            .filter(|memory| memory.pending > 0)
            .filter_map(|memory| Some((memory.pending, snapshot.project(memory.project)?.clone())))
            .collect();
        let mut rows = vec![];
        for (count, project) in groups {
            rows.push(self.render_group(count, &project, cx));
            let proposals = self.proposals.get(&project.id).map(|(_, proposals)| &**proposals);
            for proposal in proposals.unwrap_or_default() {
                rows.extend(self.render_similar(&project, proposal, cx));
            }
        }
        rows
    }

    fn render_group(&self, count: usize, project: &Project, cx: &mut Context<Self>) -> AnyElement {
        let id = project.id;
        let noun = if count == 1 { "memory" } else { "memories" };
        let text = format!("{count} {noun} to review in {}", project.name);
        let proposals = self.proposals.get(&id).map(|(_, proposals)| &**proposals).unwrap_or_default();
        let name = SharedString::from(format!("review-approve-all-{id}"));
        let save = similar::save_all(name, proposals).map(|(button, ids)| {
            let project = project.clone();
            button.disabled(ids.iter().all(|id| self.decided.contains(id))).on_click(cx.listener(
                move |this, _, window, cx| {
                    let action = MemoryAction::Approve { proposals: ids.clone(), replace: None };
                    this.decide(&project, ids.clone(), action, window, cx);
                },
            ))
        });
        h_flex()
            .gap_3()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(Icon::new(IconName::BookOpen).small().text_color(cx.theme().muted_foreground))
            .child(div().flex_1().min_w_0().truncate().child(names::selectable(
                named("review-text", &id.to_string()),
                text,
                &[&project.name],
                cx,
            )))
            .children(save)
            .child(
                Button::new(SharedString::from(format!("review-open-{id}")))
                    .small()
                    .ghost()
                    .label("Review")
                    .on_click(move |_, window, cx| {
                        Workspace::defer(window, cx, move |w, window, cx| w.show_memory(id, window, cx));
                    }),
            )
            .into_any_element()
    }

    /// A proposal next to the memory that it repeats or contradicts, if there
    /// is one.
    fn render_similar(
        &self,
        project: &Project,
        proposal: &Proposal,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (memory, same) = model::memory::closest(proposal)?;
        let (id, old) = (proposal.id, memory.id);
        let decided = self.decided.contains(&id);
        let action = |button: Button, action: MemoryAction| {
            let project = project.clone();
            button.disabled(decided).on_click(cx.listener(move |this, _, window, cx| {
                this.decide(&project, vec![id], action.clone(), window, cx);
            }))
        };
        let approve = |replace| MemoryAction::Approve { proposals: vec![id], replace };
        let name = id.to_string();
        let other_topic = similar::other_topic(&proposal.draft, &memory.draft);
        // With another topic, the one that loses nothing stands out.
        let (replace, save) =
            (button("memory-replace", &name, "Replace"), button("memory-save", &name, "Save"));
        let (replace, save) = match other_topic {
            Some(_) => (replace, save.primary()),
            None => (replace.primary(), save),
        };
        let replace = action(replace, approve(Some(old)));
        // With the same topic, saving it is replacing the other one.
        let save = (!same).then(|| action(save, approve(None)));
        let reject = MemoryAction::Reject { proposals: vec![id], reason: String::new() };
        let discard = action(button("memory-discard", &name, "Discard").ghost(), reject);
        let others = match proposal.similar.len() {
            0 | 1 => None,
            2 => Some("There is another one about the same: see it in Review.".to_owned()),
            n => Some(format!("There are {} more about the same: see them in Review.", n - 1)),
        };
        let kind = model::memory::kind_name(proposal.draft.kind);
        let heading = format!("Proposed · {kind} · {}", model::memory::who(&proposal.by));
        Some(
            h_flex()
                .id(SharedString::from(format!("review-similar-{id}")))
                .test_support()
                .items_start()
                .gap_3()
                .px_4()
                .py_4()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .mt(rems(0.2))
                        .flex_shrink_0()
                        .child(Icon::new(IconName::Copy).small().text_color(cx.theme().muted_foreground)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .max_w(rems(48.))
                        .gap_3()
                        .child(div().text_sm().child(names::selectable(
                            "about",
                            "This one is like another that is saved",
                            &[],
                            cx,
                        )))
                        .child(
                            h_flex()
                                .items_stretch()
                                .gap_3()
                                .child(similar::said("proposed", heading, &proposal.draft, cx))
                                .child(similar::said(
                                    "saved",
                                    similar::saved_heading(memory, same),
                                    &memory.draft,
                                    cx,
                                )),
                        )
                        .children(others.map(|text| {
                            let text = names::selectable("others", text, &[], cx);
                            div().text_xs().text_color(cx.theme().muted_foreground).child(text)
                        }))
                        .children(other_topic.map(|text| {
                            div()
                                .id(SharedString::from(format!("other-topic-{id}")))
                                .test_support()
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child(names::selectable("other-topic", text, &[], cx))
                        }))
                        .child(h_flex().gap_2().child(replace).children(save).child(discard)),
                )
                .into_any_element(),
        )
    }
}
