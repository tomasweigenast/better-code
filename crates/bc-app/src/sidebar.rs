//! The projects and their sessions.

use std::collections::{HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::time::Duration;

use bc_proto::{
    Agent, AgentId, Plan, PlanId, PlanRef, PlanStatus, Project, ProjectId, Session, SessionId, Snapshot, now,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Connection, Core};
use crate::empty::restart_button;
use crate::flow_view::go_to_stage;
use crate::menus::{
    NewProject, OpenSettings, agent_menu, new_session_menu, open_agent_item, plan_menu, project_menu,
    session_menu,
};
use crate::model;
use crate::model::plan::Doing;
use crate::motion::{self, Rows};
use crate::names;
use crate::settings_panel::more_menu;
use crate::state_icon::{agent_icon, doing_icon, plan_icon, state_icon};
use crate::workspace::Workspace;

/// How often the relative times are painted again.
const TICK: Duration = Duration::from_secs(30);
/// The hint covers the rows around: only for who waits for it.
const HINT_DELAY: Duration = Duration::from_millis(1200);

/// What the current tab is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Selected {
    Session(SessionId),
    Agent(AgentId),
    Tasks(ProjectId),
    Memory(ProjectId),
    Plan(PlanId),
    Inbox,
    Settings,
}

/// How far below its project an agent is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Depth {
    /// Below a session or a plan of the project.
    One,
    /// Below a session of a plan, which is below the plan.
    Two,
}

impl Depth {
    fn indent<E: Styled>(self, row: E) -> E {
        match self {
            Self::One => row.ml_6(),
            Self::Two => row.ml_12(),
        }
    }
}

/// A line under a project.
#[derive(Clone)]
enum Line {
    /// The tasks of the project, always there.
    Tasks,
    /// The memory of the project, if it is on or has something.
    Memory,
    Plan(Box<Plan>),
    /// The ones that ended before the last one.
    PastPlans(Vec<Plan>),
    Session(Box<Session>),
    /// It works, under the session or the plan that started it.
    Agent {
        agent: Box<Agent>,
        depth: Depth,
    },
    /// The agents of a session, or of none, whose work is over.
    Finished {
        session: Option<SessionId>,
        agents: Vec<Agent>,
        depth: Depth,
    },
}

impl Line {
    fn id(&self) -> SharedString {
        match self {
            Line::Tasks => "tasks".into(),
            Line::Memory => "memory".into(),
            Line::Plan(plan) => format!("plan-{}", plan.id),
            Line::PastPlans(_) => "past-plans".into(),
            Line::Session(session) => format!("session-{}", session.id),
            Line::Agent { agent, .. } => format!("agent-{}", agent.id),
            Line::Finished { session: Some(session), .. } => format!("finished-{session}"),
            Line::Finished { session: None, .. } => "finished".into(),
        }
        .into()
    }

    fn under(snapshot: &Snapshot, project: ProjectId) -> Vec<Self> {
        let agents = |session: Option<&SessionId>| {
            let all = model::agents(snapshot, project, session.map(String::as_str));
            Self::agents(all, session, Depth::One)
        };
        let sessions = model::project_sessions(snapshot, project);
        let with_agents = sessions
            .into_iter()
            .flat_map(|s| std::iter::once(Self::Session(s.clone().into())).chain(agents(Some(&s.id))));
        let plans = Self::plans(snapshot, project);
        let saved = snapshot.memory(project).is_some_and(|memory| memory.memories + memory.pending > 0);
        let memory = (snapshot.settings.memory.enabled || saved).then_some(Self::Memory);
        std::iter::once(Self::Tasks)
            .chain(memory)
            .chain(plans)
            .chain(with_agents)
            .chain(agents(None))
            .collect()
    }

    /// The ones that work, and then a line for those that ended.
    fn agents(all: Vec<&Agent>, session: Option<&SessionId>, depth: Depth) -> Vec<Self> {
        let (active, over): (Vec<_>, Vec<_>) = all.into_iter().cloned().partition(Agent::active);
        let mut lines: Vec<_> =
            active.into_iter().map(|agent| Self::Agent { agent: agent.into(), depth }).collect();
        if !over.is_empty() {
            lines.push(Self::Finished { session: session.cloned(), agents: over, depth });
        }
        lines
    }

    /// The plans of a project, each one with what works for it. The agents of
    /// a session go below it.
    fn plans(snapshot: &Snapshot, project: ProjectId) -> Vec<Self> {
        let all = snapshot.plans.iter().filter(|plan| plan.project == project).cloned();
        let of = |work: &Option<PlanRef>, plan: &Plan| work.as_ref().is_some_and(|of| of.plan == plan.id);
        // Something may still work for one that ended.
        let is_over = |plan: &Plan| {
            plan.status == PlanStatus::Done
                && !snapshot.sessions.iter().any(|s| s.running() && of(&s.plan, plan))
                && !snapshot.agents.iter().any(|a| a.active() && of(&a.plan, plan))
        };
        let (mut ended, open): (Vec<_>, Vec<_>) = all.partition(is_over);
        ended.sort_by_key(|plan| plan.ended_at);
        let last = ended.pop();
        let mut lines = vec![];
        for plan in open.into_iter().chain(last) {
            let sessions = snapshot.sessions.iter().filter(|s| s.running() && of(&s.plan, &plan));
            let sessions: Vec<_> = sessions.collect();
            let is_below = |agent: &Agent| sessions.iter().any(|s| agent.session.as_ref() == Some(&s.id));
            let agents = snapshot.agents.iter().filter(|a| a.active() && of(&a.plan, &plan) && !is_below(a));
            let agents: Vec<_> =
                agents.map(|a| Self::Agent { agent: a.clone().into(), depth: Depth::One }).collect();
            lines.push(Self::Plan(plan.clone().into()));
            for session in &sessions {
                lines.push(Self::Session((*session).clone().into()));
                let all = model::agents_of_session(snapshot, &session.id);
                lines.extend(Self::agents(all, Some(&session.id), Depth::Two));
            }
            lines.extend(agents);
        }
        if !ended.is_empty() {
            lines.push(Self::PastPlans(ended));
        }
        lines
    }
}

pub struct Sidebar {
    core: Entity<Core>,
    selected: Option<Selected>,
    collapsed: HashSet<ProjectId>,
    projects: Rows<Project>,
    /// By project. Empty until the first state arrives.
    lines: HashMap<ProjectId, Rows<Line>>,
    _tick: Task<()>,
    _subscription: Subscription,
}

impl Sidebar {
    pub fn new(core: Entity<Core>, cx: &mut Context<Self>) -> Self {
        Self {
            _subscription: cx.observe(&core, |_, _, cx| cx.notify()),
            core,
            selected: None,
            collapsed: HashSet::new(),
            projects: Rows::default(),
            lines: HashMap::new(),
            _tick: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(TICK).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }),
        }
    }

    pub fn select(&mut self, selected: Option<Selected>, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            cx.notify();
        }
    }

    /// Brings the rows up to date. What is there from the start does not move.
    fn update_rows(&mut self, cx: &App) {
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let snapshot = &self.core.read(cx).snapshot;
        let first = |empty| if empty { Duration::ZERO } else { duration };
        for project in &snapshot.projects {
            let new = !self.lines.contains_key(&project.id);
            let lines = Line::under(snapshot, project.id);
            self.lines.entry(project.id).or_default().set(lines, Line::id, now, first(new));
        }
        let time = first(self.projects.is_empty());
        self.projects.set(snapshot.projects.iter().cloned(), |p| p.id, now, time);
        let shown: HashSet<_> = self.projects.iter(now, duration).map(|(p, ..)| p.id).collect();
        self.lines.retain(|id, _| shown.contains(id));
    }

    fn is_moving(&self) -> bool {
        self.projects.is_moving() || self.lines.values().any(Rows::is_moving)
    }

    fn row(
        &self,
        id: impl Into<ElementId>,
        selected: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let id = id.into();
        let shade =
            motion::toggle(ElementId::NamedChild(id.clone().into(), "selected".into()), selected, window, cx);
        let theme = cx.theme();
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_selected(selected)
            .tab_index(0)
            .mx_2()
            .px_2()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .map(|row| match selected {
                true => row.text_color(theme.sidebar_accent_foreground),
                false => row.hover(|s| s.bg(theme.list_hover)),
            })
            .when(shade > 0., |row| row.bg(theme.sidebar_accent.opacity(shade)))
    }

    fn render_inbox(&self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let snapshot = &self.core.read(cx).snapshot;
        // A group of proposals counts once, as the project it is in.
        let reviews = snapshot.memory.iter().filter(|memory| memory.pending > 0).count();
        let count = model::inbox(snapshot).len() + reviews;
        let row = self.row("inbox", self.selected == Some(Selected::Inbox), window, cx);
        let theme = cx.theme();
        row.test_support()
            .aria_label(format!("Inbox, {count} waiting"))
            .h_8()
            .text_sm()
            .child(Icon::new(IconName::Inbox).small().text_color(theme.muted_foreground))
            .child(div().flex_1().child("Inbox"))
            .when(count > 0, |row| {
                let badge = h_flex()
                    .justify_center()
                    .min_w_5()
                    .h_5()
                    .px_1()
                    .rounded_full()
                    .bg(theme.warning)
                    .text_color(theme.warning_foreground)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(count.to_string());
                row.child(motion::fade_in(("waiting", count), badge, cx))
            })
            .on_click(|_, window, cx| {
                Workspace::defer(window, cx, |w, window, cx| w.show_inbox(window, cx));
            })
    }

    fn render_footer(&self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let settings = self.row("settings", self.selected == Some(Selected::Settings), window, cx);
        let theme = cx.theme();
        h_flex()
            .py_2()
            .pr_3()
            .border_t_1()
            .border_color(theme.sidebar_border)
            .child(
                settings
                    .test_support()
                    .aria_label("Settings")
                    .flex_1()
                    .h_8()
                    .text_sm()
                    .child(Icon::new(IconName::Settings).small().text_color(theme.muted_foreground))
                    .child("Settings")
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
            )
            .child(
                Button::new("more")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("More")
                    .dropdown_menu(|menu, _, _| more_menu(menu)),
            )
    }

    fn render_project(
        &self,
        project: &Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = project.id;
        let open = !self.collapsed.contains(&id);
        let shown = motion::toggle(("project-open", id as u64), open, window, cx);
        let muted = cx.theme().muted_foreground;
        let chevron = Icon::new(IconName::ChevronRight).rotate(radians(shown * FRAC_PI_2));
        let header = self
            .row(("project", id as u64), false, window, cx)
            .test_support()
            .aria_label(project.name.clone())
            .aria_expanded(open)
            .h_8()
            .pr_1()
            .text_sm()
            .child(chevron.xsmall().text_color(muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(project.name.clone()),
            )
            .child(
                Button::new(("new-session", id as u64))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip(format!("New session in {}", project.name))
                    .dropdown_menu(move |menu, _, cx| new_session_menu(menu, id, cx)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.collapsed.remove(&id) {
                    this.collapsed.insert(id);
                }
                Workspace::defer(window, cx, move |w, _, cx| w.choose_project(id, cx));
                cx.notify();
            }))
            .context_menu(move |menu, window, cx| project_menu(menu, id, window, cx));
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let mut rows = vec![];
        let mut empty = true;
        for (line, progress, leaving) in self.lines.get(&id).iter().flat_map(|r| r.iter(now, duration)) {
            empty &= matches!(line, Line::Tasks | Line::Memory);
            let row = match line {
                Line::Tasks => self.render_tasks(id, window, cx),
                Line::Memory => self.render_memory(id, window, cx),
                Line::Plan(plan) => self.render_plan(plan, window, cx),
                Line::PastPlans(plans) => self.render_past_plans(id, plans, cx),
                Line::Session(session) => self.render_session(session, project, window, cx),
                Line::Agent { agent, depth } => self.render_agent(agent, *depth, window, cx),
                Line::Finished { agents, depth, .. } => self.render_finished(line.id(), agents, *depth, cx),
            };
            // One that leaves is gone already, whatever is clicked.
            let row = div()
                .pt_0p5()
                .child(row)
                .when(leaving, |row| row.child(div().absolute().inset_0().occlude()));
            rows.push(motion::reveal(SharedString::from(format!("row-{}", line.id())), progress, row));
        }
        if empty && !rows.is_empty() {
            let none = div().pl_8().py_1().text_xs().text_color(muted).child("No sessions");
            rows.push(motion::reveal("none", 1., none));
        }
        let list =
            (shown > 0.).then(|| motion::reveal(("sessions", id as u64), shown, v_flex().children(rows)));
        v_flex().child(header).children(list)
    }

    fn render_tasks(&self, project: ProjectId, window: &mut Window, cx: &mut App) -> AnyElement {
        let count = self.core.read(cx).snapshot.tasks(project).count();
        let selected = self.selected == Some(Selected::Tasks(project));
        let row = self.row(("tasks", project as u64), selected, window, cx);
        let muted = cx.theme().muted_foreground;
        row.test_support()
            .aria_label(format!("Tasks, {count} in the queue"))
            .h_7()
            .text_sm()
            .child(Icon::new(IconName::ListTodo).small().text_color(muted))
            .child(div().flex_1().child("Tasks"))
            .when(count > 0, |row| {
                let count_ = div().text_xs().text_color(muted).child(count.to_string());
                row.child(motion::fade_in(("queued", count), count_, cx))
            })
            .on_click(move |_, window, cx| {
                Workspace::defer(window, cx, move |w, window, cx| w.show_tasks(project, window, cx));
            })
            .into_any_element()
    }

    fn render_memory(&self, project: ProjectId, window: &mut Window, cx: &mut App) -> AnyElement {
        let memory = self.core.read(cx).snapshot.memory(project);
        let summary = memory.map(model::memory::summary).unwrap_or_default();
        let count = memory.map_or(0, |memory| memory.memories);
        let selected = self.selected == Some(Selected::Memory(project));
        let row = self.row(("memory", project as u64), selected, window, cx);
        let muted = cx.theme().muted_foreground;
        row.test_support()
            .aria_label(format!("Memory, {summary}"))
            .h_7()
            .text_sm()
            .child(Icon::new(IconName::BookOpen).small().text_color(muted))
            .child(div().flex_1().child("Memory"))
            .when(count > 0, |row| {
                let count_ = div().text_xs().text_color(muted).child(count.to_string());
                row.child(motion::fade_in(("remembered", count), count_, cx))
            })
            .on_click(move |_, window, cx| {
                Workspace::defer(window, cx, move |w, window, cx| w.show_memory(project, window, cx));
            })
            .into_any_element()
    }

    fn render_plan(&self, plan: &Plan, window: &mut Window, cx: &mut App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let snapshot = &self.core.read(cx).snapshot;
        let icon = plan_icon(plan, snapshot, cx).into_any_element();
        let doing = model::plan::describe(snapshot, plan);
        let progress = (plan.status != PlanStatus::Done)
            .then(|| format!("{}/{}", model::plan::done(plan), plan.stages.len()));
        let (id, label) = (plan.id.clone(), plan.label().to_owned());
        let selected = self.selected == Some(Selected::Plan(id.clone()));
        let (hint, menu_id) = (format!("{label}\n{doing}"), id.clone());
        self.row(SharedString::from(format!("plan-{id}")), selected, window, cx)
            .test_support()
            .aria_label(format!("Plan {label}, {doing}"))
            .h_7()
            .text_sm()
            .child(icon)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(progress.map(|done| div().flex_shrink_0().text_xs().text_color(muted).child(done)))
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .tooltip_show_delay(HINT_DELAY)
            .on_click(go_to_stage(PlanRef { plan: id, stage: None }))
            .context_menu(move |menu, _, cx| plan_menu(menu, &menu_id, cx))
            .into_any_element()
    }

    /// One line for all of them, like the agents.
    fn render_past_plans(&self, project: ProjectId, plans: &[Plan], cx: &App) -> AnyElement {
        let label = match plans.len() {
            1 => "1 older plan".into(),
            n => format!("{n} older plans"),
        };
        let plans: Vec<_> = plans.iter().map(|plan| (plan.id.clone(), plan.label().to_owned())).collect();
        h_flex()
            .mx_2()
            .child(
                Button::new(("past-plans", project as u64))
                    .ghost()
                    .xsmall()
                    .label(label)
                    .text_color(cx.theme().muted_foreground)
                    .dropdown_menu(move |menu, _, _| {
                        // The last ones first.
                        plans.iter().rev().fold(menu, |menu, (id, label)| {
                            let go = go_to_stage(PlanRef { plan: id.clone(), stage: None });
                            menu.item(PopupMenuItem::new(label.clone()).on_click(go))
                        })
                    }),
            )
            .into_any_element()
    }

    fn render_session(
        &self,
        session: &Session,
        project: &Project,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (id, menu_id) = (session.id.clone(), session.id.clone());
        let selected = self.selected == Some(Selected::Session(session.id.clone()));
        let core = self.core.read(cx);
        let flow = core.snapshot.session_flow(&session.id);
        let (label, state) = (model::label(session), model::describe(session, flow));
        let (icon, detail) = (state_icon(session, flow, cx), model::detail(session, Some(project), flow));
        // One that ended does not call for attention.
        let folders = project.folders.iter().filter(|_| session.running());
        let folders: Vec<_> = folders.map(|folder| &*folder.alias).collect();
        let hint = format!("{label}\n{state} · {}", model::short_path(&session.cwd));
        self.row(SharedString::from(format!("session-{id}")), selected, window, cx)
            .test_support()
            .when(session.plan.is_some(), |row| row.ml_6())
            .aria_label(format!("{label}, {state}"))
            .py(rems(0.2))
            .items_start()
            .line_height(relative(1.4))
            .when(!session.running(), |row| row.text_color(muted))
            .child(div().mt(rems(0.2)).flex_shrink_0().child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(model::ago(now(), model::changed_at(session))),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(names::stand_out(detail, &folders, cx)),
                    ),
            )
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .tooltip_show_delay(HINT_DELAY)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                Workspace::defer(window, cx, move |w, window, cx| w.open(&id, None, window, cx));
            })
            .context_menu(move |menu, _, cx| session_menu(menu, &menu_id, cx))
            .into_any_element()
    }

    fn render_agent(&self, agent: &Agent, depth: Depth, window: &mut Window, cx: &mut App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (id, menu_id) = (agent.id.clone(), agent.id.clone());
        let selected = self.selected == Some(Selected::Agent(agent.id.clone()));
        let label = format!("{}: {}", agent.role, agent.title);
        let doing = model::agent_doing(agent).filter(|_| !agent.needs_user());
        let asks = Doing::Asking;
        let asking =
            self.core.read(cx).snapshot.questions.iter().any(|q| q.agent.as_ref() == Some(&agent.id));
        let state = if asking { asks.label() } else { model::agent_state(agent).into() };
        let doing = doing.filter(|_| !asking).unwrap_or_else(|| state.clone());
        let row = self.row(SharedString::from(format!("agent-{id}")), selected, window, cx);
        depth
            .indent(row)
            .test_support()
            .aria_label(format!("{label}, {state}"))
            .h_6()
            .text_xs()
            .child(match asking {
                true => doing_icon(&asks, cx).into_any_element(),
                false => agent_icon(agent, cx).into_any_element(),
            })
            .child(div().flex_shrink_0().max_w(relative(0.5)).truncate().child(agent.role.clone()))
            .child(div().flex_1().min_w_0().truncate().text_color(muted).child(doing))
            .child(div().flex_shrink_0().text_color(muted).child(model::ago(now(), agent.started_at)))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .tooltip_show_delay(HINT_DELAY)
            .on_click(move |_, window, cx| {
                let id = id.clone();
                Workspace::defer(window, cx, move |w, window, cx| w.open_agent(&id, window, cx));
            })
            .context_menu(move |menu, window, cx| agent_menu(menu, &menu_id, window, cx))
            .into_any_element()
    }

    /// One line for all of them, or they would fill the list.
    fn render_finished(&self, id: SharedString, agents: &[Agent], depth: Depth, cx: &App) -> AnyElement {
        let label = match agents.len() {
            1 => "1 finished agent".into(),
            n => format!("{n} finished agents"),
        };
        let agents = agents.to_vec();
        depth
            .indent(h_flex())
            .pl_2()
            .child(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .label(label)
                    .text_color(cx.theme().muted_foreground)
                    .dropdown_menu(move |menu, _, _| {
                        // The last ones first.
                        agents.iter().rev().fold(menu, |menu, agent| menu.item(open_agent_item(agent)))
                    }),
            )
            .into_any_element()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let core = self.core.read(cx);
        let lost = core.is_loaded() && !core.is_connected();
        let other_version = core.connection == Connection::OtherVersion;
        let stale = core.stale() && core.is_connected();
        let offered = core.release_offered().cloned();
        let notice = core.core_version.clone().unwrap_or_default();
        self.update_rows(cx);
        if self.is_moving() {
            window.request_animation_frame();
        }
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let mut projects = vec![];
        for (project, progress, _) in self.projects.iter(now, duration) {
            let row = div().pb_2().child(self.render_project(project, window, cx));
            projects.push(motion::reveal(("project-row", project.id as u64), progress, row));
        }
        let inbox = self.render_inbox(window, cx);
        let footer = self.render_footer(window, cx);
        let theme = cx.theme();
        v_flex()
            .size_full()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_foreground)
            .child(div().py_2().child(inbox))
            .child(
                h_flex()
                    .h_8()
                    .pl_4()
                    .pr_3()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Projects")
                    .child(
                        Button::new("new-project")
                            .ghost()
                            .xsmall()
                            .icon(IconName::FolderPlus)
                            .tooltip("New project…")
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewProject), cx)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(v_flex().size_full().overflow_y_scrollbar().pb_1().children(projects)),
            )
            .child(footer)
            .when(lost, |sidebar| {
                let bar = h_flex()
                    .h_8()
                    .px_4()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(IconName::Unplug).xsmall())
                    .map(|bar| match other_version {
                        true => bar
                            .child(div().flex_1().child("The core was updated"))
                            .child(restart_button().xsmall()),
                        false => bar.child("Reconnecting to the core…"),
                    });
                sidebar.child(motion::fade_in("lost", bar, cx))
            })
            .when_some(offered, |sidebar, release| {
                // Quiet: a link to the release, and it can be dismissed for that version.
                let (url, version) = (release.url.clone(), release.version.clone());
                let bar = h_flex()
                    .min_h_8()
                    .px_4()
                    .py_1()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(div().flex_1().min_w_0().truncate().child(format!("{} is out", release.version)))
                    .child(Button::new("update-open").ghost().xsmall().label("Notes").on_click(
                        move |_, _, cx| {
                            if crate::updates::is_release_page(&url) {
                                cx.open_url(&url);
                            }
                        },
                    ))
                    .child(Button::new("update-dismiss").ghost().xsmall().label("Dismiss").on_click(
                        move |_, _, cx| {
                            let version = version.clone();
                            Core::global(cx).update(cx, |core, cx| core.dismiss_release(version, cx));
                        },
                    ));
                sidebar.child(motion::fade_in("release", bar, cx))
            })
            .when(stale, |sidebar| {
                // Until then the sessions, the plans and the skills are the ones of the
                // old version, so what is new seems to be missing.
                let what = format!("The core still runs {notice}");
                let why = format!("Restart it to use what is new in {}.", env!("CARGO_PKG_VERSION"));
                let bar = v_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(theme.sidebar_border)
                    .text_xs()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(Icon::new(IconName::RefreshCw).xsmall().text_color(theme.warning).mt_0p5())
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(what))
                                    .child(div().text_color(theme.muted_foreground).child(why)),
                            ),
                    )
                    .child(
                        Button::new("restart-notice")
                            .outline()
                            .small()
                            .label("Restart core…")
                            .on_click(|_, window, cx| Core::ask_restart(window, cx)),
                    );
                sidebar.child(motion::fade_in("stale", bar, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    // Not all of it: GPUI has a `test` of its own.
    use super::{Depth, Line};
    use crate::model::plan::tests::plan;
    use crate::model::tests::{agent, session};
    use bc_proto::{
        Activity, Agent, AgentStatus, Plan, PlanRef, PlanStatus, Session, SessionStatus, Snapshot,
    };

    fn ids(snapshot: &Snapshot) -> Vec<String> {
        let depth = |line: &Line| match line {
            Line::Agent { depth, .. } | Line::Finished { depth, .. } => match depth {
                Depth::One => "- ",
                Depth::Two => "-- ",
            },
            _ => "",
        };
        Line::plans(snapshot, 1).iter().map(|line| format!("{}{}", depth(line), line.id())).collect()
    }

    #[test]
    fn what_a_session_of_a_plan_delegates_is_below_it() {
        let of = Some(PlanRef::stage("m", "a"));
        let own = |agent: Agent| Agent { plan: of.clone(), ..agent };
        let mut snapshot = Snapshot {
            plans: vec![plan("m", PlanStatus::Running)],
            sessions: vec![Session { plan: of.clone(), ..session("s", 1, Activity::Working) }],
            agents: vec![
                own(agent("done", Some("s"), AgentStatus::Done)),
                own(agent("helper", Some("s"), AgentStatus::Running)),
                own(agent("headless", None, AgentStatus::Running)),
            ],
            ..Snapshot::default()
        };
        assert_eq!(
            ids(&snapshot),
            ["plan-m", "session-s", "-- agent-helper", "-- finished-s", "- agent-headless"]
        );
        snapshot.sessions[0].status = SessionStatus::Ended { code: 0 };
        assert_eq!(ids(&snapshot), ["plan-m", "- agent-helper", "- agent-headless"], "its session is gone");
    }

    #[test]
    fn a_plan_that_ended_is_seen_while_something_works_for_it() {
        let ended = |id: &str, at| Plan { ended_at: Some(at), ..plan(id, PlanStatus::Done) };
        let working =
            Agent { plan: Some(PlanRef::stage("old", "a")), ..agent("x", None, AgentStatus::Running) };
        let mut snapshot = Snapshot {
            plans: vec![ended("old", 1), ended("new", 2)],
            agents: vec![working],
            ..Snapshot::default()
        };
        assert_eq!(ids(&snapshot), ["plan-old", "- agent-x", "plan-new"]);
        snapshot.agents.clear();
        assert_eq!(ids(&snapshot), ["plan-new", "past-plans"]);
    }
}
