//! A stage of a plan: what it has to do, what the checks found, who worked on
//! it and what changed.

use std::rc::Rc;

use bc_domain::plan::StageRun;
use bc_proto::{
    Agent, AgentId, CommitInfo, Flow, OnDone, Origin, Plan, PlanRef, PlanStage, ProjectConfig, Reply,
    RepoChanges, Request, Session, Stage, StageId, StageKind, StageStatus, now,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::criteria;
use super::graph::Span;
use super::stage_form::StageForm;
use super::{alert, detail_header};
use crate::agent_panel::AgentPanel;
use crate::checks_view::ChecksView;
use crate::core::Core;
use crate::diff_pane::DiffPane;
use crate::flow_view::{
    approval_buttons, boxed, change_look, dismissed_section, go_to, lines_changed, named, section,
    stopped_buttons,
};
use crate::menus::{stage_menu, switch_stage_menu};
use crate::model::plan::{self, Doing};
use crate::model::{self, checks, flow, usage};
use crate::names;
use crate::prose::Page;
use crate::state_icon::{agent_icon, doing_icon, state_icon};

/// How wide what is read may get.
const COLUMN: f32 = 56.;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Task,
    Criteria,
    Checks,
    Work,
    Changes,
}

/// What tells that there may be something new to read about the stage.
#[derive(Clone, Debug, PartialEq)]
struct Version {
    status: StageStatus,
    attempt: u32,
    flow: Option<u64>,
    /// The ones that the state has, and whether they work.
    agents: Vec<(AgentId, bool)>,
}

/// Everything that is shown of the state. It is worked out when the state
/// changes and not when the stage is drawn, which happens in each frame of a
/// scroll.
#[derive(PartialEq)]
struct Seen {
    plan: Rc<Plan>,
    run: StageRun,
    doing: Doing,
    time: Option<Span>,
    /// The time that was shown: when it is another, it is drawn again.
    shown_time: Option<String>,
    spent: String,
    flow: Option<Flow>,
    /// Whether the user decided about its flow.
    decided: bool,
    /// Whether the core is of another version, which hides some of the buttons.
    stale: bool,
    session: Option<Session>,
    /// The ones that the state has.
    agents: Vec<Agent>,
}

impl Seen {
    /// With the plan of `before` if it is still the same: it can be long.
    fn new(work: &PlanRef, before: Option<&Seen>, core: &Core) -> Option<Self> {
        let snapshot = &core.snapshot;
        let plan = snapshot.plan(&work.plan)?;
        let stage = plan.stage(work.stage.as_deref()?)?;
        let default = ProjectConfig::default();
        let config = core.config(plan.project).unwrap_or(&default);
        let time = stage.started_at.filter(|_| stage.ended_at.is_some() || stage.status.active());
        let time = time.map(|start| Span { start, end: stage.ended_at });
        let flow = snapshot.flow(&work.flow());
        Some(Self {
            run: plan::run(plan, &stage.id, snapshot.project(plan.project), config)?,
            doing: plan::doing(snapshot, plan, stage),
            time,
            shown_time: time.map(Span::text),
            spent: usage::line(&usage::of_stage(snapshot, &plan.id, &stage.id)),
            decided: flow.is_some_and(|flow| core.is_decided(flow)),
            stale: core.stale(),
            flow: flow.cloned(),
            session: stage.session.as_ref().and_then(|id| snapshot.session(id)).cloned(),
            agents: snapshot.agents.iter().filter(|a| a.plan.as_ref() == Some(work)).cloned().collect(),
            plan: match before {
                Some(before) if *before.plan == *plan => before.plan.clone(),
                _ => Rc::new(plan.clone()),
            },
        })
    }
}

/// What a stage changed.
struct Changes {
    repos: Vec<RepoChanges>,
    problem: Option<String>,
}

pub struct StageView {
    work: PlanRef,
    core: Entity<Core>,
    /// None when the stage is not there any more.
    seen: Option<Rc<Seen>>,
    /// For when what had the focus goes away.
    focus: FocusHandle,
    tab: Tab,
    /// What it has to do, below its facts.
    task: Entity<Page>,
    checks: Entity<ChecksView>,
    /// Everyone who worked on it, the last ones first.
    agents: Vec<Agent>,
    /// The one whose work is shown, and whether the user chose it.
    shown: Option<(Entity<AgentPanel>, bool)>,
    /// None until they are read.
    changes: Option<Result<Changes, SharedString>>,
    diff: Option<Entity<DiffPane>>,
    form: Option<Entity<StageForm>>,
    /// The ones that were read last.
    agents_of: Option<Version>,
    changes_of: Option<Version>,
    _reading_agents: Task<()>,
    _reading_changes: Task<()>,
    _subscription: Subscription,
    #[cfg(test)]
    pub draws: usize,
}

impl StageView {
    pub fn new(work: PlanRef, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let view = cx.entity().downgrade();
        // Fails when the tab was closed.
        let facts = move |_: &mut Window, cx: &mut App| {
            div()
                .id("stage-facts")
                .test_support()
                .children(view.upgrade().and_then(|view| view.read(cx).render_facts(true, cx)))
        };
        let mut this = Self {
            task: cx.new(|cx| Page::new(facts, cx)),
            checks: cx.new(|cx| ChecksView::new(work.flow(), cx)),
            work,
            seen: None,
            focus: cx.focus_handle(),
            tab: Tab::Task,
            agents: vec![],
            shown: None,
            changes: None,
            diff: None,
            form: None,
            agents_of: None,
            changes_of: None,
            _reading_agents: Task::ready(()),
            _reading_changes: Task::ready(()),
            _subscription: cx.observe(&core, |this, _, cx| this.follow(cx)),
            core,
            #[cfg(test)]
            draws: 0,
        };
        this.follow(cx);
        this
    }

    /// Whether there is something in it that was not saved.
    pub fn is_editing(&self) -> bool {
        self.form.is_some()
    }

    fn id(&self) -> StageId {
        self.work.stage.clone().unwrap_or_default()
    }

    fn plan(&self) -> Option<(&Plan, &PlanStage)> {
        let plan = &*self.seen.as_ref()?.plan;
        Some((plan, plan.stage(self.work.stage.as_deref()?)?))
    }

    fn flow(&self) -> Option<&Flow> {
        self.seen.as_ref()?.flow.as_ref()
    }

    fn version(&self) -> Option<Version> {
        let (_, stage) = self.plan()?;
        let agents = self.seen.iter().flat_map(|seen| &seen.agents);
        Some(Version {
            status: stage.status,
            attempt: stage.attempt,
            flow: self.flow().map(|flow| flow.revision),
            agents: agents.map(|agent| (agent.id.clone(), agent.active())).collect(),
        })
    }

    /// Looks at the state again, and is drawn again only if it shows something else.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let seen = Seen::new(&self.work, self.seen.as_deref(), self.core.read(cx));
        if self.seen.as_deref() != seen.as_ref() {
            self.seen = seen.map(Rc::new);
            cx.notify();
        }
        let version = self.version();
        if !self.core.read(cx).is_connected() || version.is_none() {
            return;
        }
        if self.agents_of != version {
            self.agents_of = version.clone();
            self.read_agents(cx);
        }
        // Only for who looks at them: it takes a look at the repositories.
        if self.tab == Tab::Changes && self.changes_of != version {
            self.changes_of = version;
            self.read_changes(cx);
        }
    }

    fn read_agents(&mut self, cx: &mut Context<Self>) {
        let request = Request::PlanAgents { plan: self.work.plan.clone(), stage: self.work.stage.clone() };
        let reply = Core::request(request, cx);
        self._reading_agents = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update(cx, |this, cx| {
                let Ok(Reply::Agents(mut agents)) = reply else { return };
                agents.reverse();
                this.agents = agents;
                this.show_last(cx);
                cx.notify();
            });
        });
    }

    /// Shows who works now, or did it last, unless the user looks at another one.
    fn show_last(&mut self, cx: &mut Context<Self>) {
        let there = |view: &Entity<AgentPanel>, cx: &App| {
            self.agents.iter().any(|agent| agent.id == *view.read(cx).agent_id())
        };
        if self.shown.as_ref().is_some_and(|(view, chosen)| *chosen && there(view, cx)) {
            return;
        }
        let last = self.agents.iter().find(|agent| agent.active()).or(self.agents.first()).cloned();
        let same = |agent: &Agent| {
            self.shown.as_ref().is_some_and(|(view, _)| *view.read(cx).agent_id() == agent.id)
        };
        match last {
            Some(agent) if same(&agent) => {}
            last => self.shown = last.map(|agent| (cx.new(|cx| AgentPanel::inside(agent, cx)), false)),
        }
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        let reply =
            Core::request(Request::StageChanges { plan: self.work.plan.clone(), stage: self.id() }, cx);
        self._reading_changes = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update(cx, |this, cx| {
                this.changes = Some(match reply {
                    Ok(Reply::Changes { repos, problem, .. }) => Ok(Changes { repos, problem }),
                    Ok(_) => Ok(Changes { repos: vec![], problem: None }),
                    Err(e) => Err(format!("{e:#}").into()),
                });
                cx.notify();
            });
        });
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
        self.follow(cx);
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let close = move |window: &mut Window, cx: &mut App| {
            // Fails when the tab was closed.
            let _ = view.update(cx, |view, cx| {
                view.form = None;
                window.focus(&view.focus, cx);
                cx.notify();
            });
        };
        self.form = Some(cx.new(|cx| StageForm::new(self.work.clone(), close, window, cx)));
        cx.notify();
    }

    fn show_diff(&mut self, repo: &RepoChanges, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (work, name, root, path) =
            (self.work.clone(), repo.name.clone(), repo.root.clone(), path.to_owned());
        let view = cx.entity().downgrade();
        self.diff = Some(cx.new(|cx| {
            DiffPane::of_stage(work, name, root, path, cx).on_close(move |window, cx| {
                // Fails when the tab was closed.
                let _ = view.update(cx, |view, cx| view.close_diff(window, cx));
            })
        }));
        cx.notify();
    }

    /// Whether there was one to close.
    pub fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.tab == Tab::Changes && self.diff.take().is_some();
        if open {
            window.focus(&self.focus, cx);
            cx.notify();
        }
        open
    }

    /// What the stage needs from the user. Only the first one is the main one.
    fn render_actions(
        &self,
        plan: &Plan,
        stage: &PlanStage,
        doing: &Doing,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let mut actions: Vec<Button> = match self.flow() {
            Some(flow) if flow.stage == Stage::Approval => approval_buttons(flow, "stage", cx),
            Some(flow) if flow.stage == Stage::Stopped => {
                let session = flow.session.clone().map(|id| {
                    Button::new("stage-session").small().label("Go to session").on_click(go_to(id))
                });
                stopped_buttons(flow, "stage", cx).into_iter().chain(session).collect()
            }
            _ => vec![],
        };
        if plan::is_retryable(stage) {
            let (origin, plan, stage) = (Origin::default(), self.work.plan.clone(), self.work.stage.clone());
            let retry = Request::RetryPlan { origin, plan, stage };
            let button = Button::new("retry-stage")
                .small()
                .label("Try again")
                .on_click(move |_, window, cx| Core::send(retry.clone(), window, cx));
            // Of one that waits for another, it is not what has to be done.
            actions.push(if *doing == Doing::Blocked { button } else { button.primary() });
        }
        if plan::is_editable(plan, stage) {
            actions.push(
                Button::new("edit-stage")
                    .small()
                    .label("Edit")
                    .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
            );
        }
        (!actions.is_empty()).then(|| h_flex().flex_wrap().gap_2().px_4().pb_3().children(actions))
    }

    fn render_menu(&self, plan: &Plan, stage: &PlanStage) -> Option<impl IntoElement + use<>> {
        let switchable = plan::is_switchable(plan, stage) && self.is_task(plan);
        let any = plan::is_stoppable(plan, stage) || plan::is_retryable(stage) || switchable;
        let work = self.work.clone();
        any.then(|| {
            Button::new("stage-menu")
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip("More")
                .dropdown_menu(move |menu, window, cx| stage_menu(menu, &work, window, cx))
        })
    }

    fn is_task(&self, plan: &Plan) -> bool {
        plan.spec.stage(&self.id()).is_some_and(|spec| spec.kind == StageKind::Task)
    }

    fn render_task(&self, run: &StageRun, cx: &mut Context<Self>) -> AnyElement {
        let prompt = run.prompt.trim();
        if prompt.is_empty() {
            return scrolls("stage-task", div().children(self.render_facts(false, cx)));
        }
        let page = self.task.update(cx, |page, cx| page.show(prompt, cx)).pl_4().text_sm();
        // The page is as wide as the tab, with its scrollbar at the edge, and
        // what is left over beside the column is room at its right.
        let page = container_query(move |size, window, _| {
            let rem = window.rem_size();
            let over = size.width - rems(COLUMN).to_pixels(rem);
            page.pr(over.max(px(0.)) + rems(1.).to_pixels(rem))
        });
        div().id("stage-task").test_support().size_full().pb_4().child(page).into_any_element()
    }

    /// Who does it and where, and what happened to it. Before a prompt, with the title of the prompt.
    fn render_facts(&self, before_prompt: bool, cx: &App) -> Option<Div> {
        let (plan, stage) = self.plan()?;
        let run = &self.seen.as_ref()?.run;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mut named_here = names::of_plan(plan);
        named_here.extend(run.folders.iter().map(|folder| &**folder));
        let error = stage.error.clone().map(|error| match stage.status {
            StageStatus::Failed => {
                alert("stage-error", IconName::CircleX, theme.danger, error, &named_here, cx)
            }
            _ => alert("stage-error", IconName::TriangleAlert, theme.warning, error, &named_here, cx),
        });
        let warnings: Vec<_> = stage
            .warnings
            .iter()
            .enumerate()
            .map(|(ix, text)| {
                alert(
                    ("stage-warning", ix),
                    IconName::TriangleAlert,
                    theme.warning,
                    text.clone(),
                    &named_here,
                    cx,
                )
            })
            .collect();
        let reason = self.flow().filter(|flow| flow.needs_user()).and_then(|flow| flow.reason.clone());
        let reason = reason
            .map(|text| alert("stage-reason", IconName::TriangleAlert, theme.warning, text, &named_here, cx));

        let row = |name: &'static str, value: AnyElement| {
            h_flex()
                .items_start()
                .gap_3()
                .min_h_6()
                .text_sm()
                .child(div().flex_shrink_0().w(rems(6.5)).text_color(muted).child(name))
                .child(div().flex_1().min_w_0().child(value))
        };
        let text = |text: String| div().child(text).into_any_element();
        let names = |text: String| div().child(names::stand_out(text, &named_here, cx)).into_any_element();
        let who = plan::worker(run);
        let who = if self.is_task(plan) && plan::is_switchable(plan, stage) {
            let work = self.work.clone();
            let label = format!("Done by {who}, hand over");
            let button = Button::new("switch-stage")
                .outline()
                .small()
                .label(who)
                .accessibility_label(label)
                .tooltip("Hand over to another agent")
                .dropdown_caret(true)
                .dropdown_menu(move |menu, window, cx| switch_stage_menu(menu, &work, window, cx));
            h_flex().child(button).into_any_element()
        } else {
            text(who)
        };
        let after = plan.spec.stage(&stage.id).map(|spec| spec.depends_on.clone()).unwrap_or_default();
        let after: Vec<_> = after.iter().map(|id| plan::title(plan, id).to_owned()).collect();
        let done = match run.on_done {
            OnDone::Auto => "Goes on if the checks find nothing",
            OnDone::Ask => "You approve it",
        };
        let facts = v_flex()
            .gap_1()
            .child(row("Done by", who))
            .when(!run.folders.is_empty(), |v| v.child(row("Works in", names(run.folders.join(", ")))))
            .when(!after.is_empty(), |v| v.child(row("After", text(after.join(", ")))))
            .child(row("At the end", text(done.into())))
            .when(run.kind == StageKind::Task && plan::has_tests(&run.checks), |v| {
                v.child(row("Tests", text(plan::tests_by_name(run.tests_by).into())))
            })
            .child(row("Branch", names(stage.branch.clone())))
            .when(stage.attempt > 1, |v| v.child(row("Attempt", text(stage.attempt.to_string()))));

        let commits: Vec<_> = stage
            .repos
            .iter()
            .filter(|repo| !repo.commits.is_empty())
            .map(|repo| (repo.name.clone(), &repo.commits))
            .collect();
        let commits = (!commits.is_empty()).then(|| {
            section("Commits", cx).children(commits.into_iter().map(|(repo, commits)| {
                v_flex()
                    .gap_1()
                    .text_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(repo))
                    .child(commit_list(commits, cx))
            }))
        });
        let parts = v_flex()
            .py_4()
            .gap_6()
            .when(error.is_some() || reason.is_some() || !warnings.is_empty(), |v| {
                v.child(v_flex().gap_2().children(error).children(reason).children(warnings))
            })
            .children(self.flow().and_then(|flow| dismissed_section(flow, cx)))
            .child(facts)
            .children(commits);
        Some(match before_prompt {
            // The text goes right below its title, as in any other section.
            true => parts.pb_0().child(section("What to do", cx)),
            false => parts.px_4().max_w(rems(COLUMN)),
        })
    }

    fn render_checks(&self, run: &StageRun, stage: &PlanStage, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let flow = self.flow().filter(|flow| !flow.checks.is_empty());
        let column = v_flex().px_4().py_4().gap_3().max_w(rems(COLUMN));
        if let Some(flow) = flow {
            let round = flow::round(flow).map(|round| format!("{round} · "));
            let about = format!("{}{}", round.unwrap_or_default(), flow::checks_result(&flow.checks));
            let column = column.child(div().text_sm().text_color(muted).child(about));
            return scrolls("stage-checks", column.child(self.checks.clone()));
        }
        let about = match (run.checks.is_empty(), stage.status) {
            (true, _) => "Nothing is checked in this stage.",
            (_, StageStatus::Done) => "It was checked. What each one did is in Work.",
            _ => "They run when the work says that it is ready.",
        };
        let rows = run.checks.iter().enumerate().flat_map(|(group, steps)| {
            steps.iter().enumerate().map(move |(ix, step)| {
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(step.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(muted).child(match (group, ix) {
                        (_, 1..) => "At the same time",
                        (0, _) => "First",
                        _ => "Then",
                    }))
                    .child(div().text_xs().text_color(muted).child(checks::choice(&step.choice)))
            })
        });
        let rows: Vec<_> = rows.collect();
        let column = column.child(div().text_sm().text_color(muted).child(about));
        scrolls("stage-checks", column.when(!rows.is_empty(), |v| v.child(boxed(cx).children(rows))))
    }

    fn render_work(&self, stage: &PlanStage, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let seen = self.seen.as_deref();
        let session = seen.and_then(|seen| seen.session.as_ref()).map(|session| {
            let icon = state_icon(session, None, cx);
            h_flex()
                .gap_2()
                .px_4()
                .h_9()
                .text_sm()
                .child(icon)
                .child(div().flex_shrink_0().child("Session"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(model::detail(session, None, None)),
                )
                .child(
                    Button::new("work-session")
                        .xsmall()
                        .label("Go to session")
                        .on_click(go_to(session.id.clone())),
                )
        });
        if session.is_none() && self.agents.is_empty() {
            let text = match stage.status {
                StageStatus::Pending | StageStatus::Blocked => "Nobody worked on it yet",
                StageStatus::Preparing => "Its worktrees are being prepared",
                _ => "There is nothing to see of who worked on it",
            };
            return empty(text, cx);
        }
        let chosen = self.shown.as_ref().map(|(view, _)| view.read(cx).agent_id().clone());
        let rows: Vec<_> = self
            .agents
            .iter()
            .map(|agent| {
                // The state knows better what it does now.
                let known = seen.and_then(|seen| seen.agents.iter().find(|known| known.id == agent.id));
                let agent = known.unwrap_or(agent);
                self.render_agent(agent, chosen.as_ref() == Some(&agent.id), cx)
            })
            .collect();
        let many = rows.len() + usize::from(session.is_some()) > 1;
        let transcript = self.shown.as_ref().map(|(view, _)| view.clone());
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .id("stage-agents")
                    .flex_shrink_0()
                    .when(many, |list| list.max_h(relative(0.35)))
                    .overflow_y_scroll()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .children(session)
                    .children(rows),
            )
            .child(div().flex_1().min_h_0().children(transcript))
            .into_any_element()
    }

    fn render_agent(&self, agent: &Agent, chosen: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let end = agent.ended_at.unwrap_or_else(now);
        let id = agent.id.clone();
        let state = model::agent_state(agent);
        h_flex()
            .id(named("agent-row", &agent.id))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{}, {state}", agent.role))
            .aria_selected(chosen)
            .tab_index(0)
            .flex_shrink_0()
            .mx_2()
            .px_2()
            .h_8()
            .gap_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .map(|row| match chosen {
                true => row.bg(theme.accent),
                false => row.hover(|s| s.bg(theme.list_hover)),
            })
            .text_sm()
            .child(agent_icon(agent, cx))
            .child(div().flex_shrink_0().child(agent.role.clone()))
            .child(
                div().flex_1().min_w_0().truncate().text_color(muted).child(
                    agent.doing.clone().unwrap_or_else(|| format!("{state} · {}", model::worker(agent))),
                ),
            )
            .child(
                div().flex_shrink_0().text_xs().text_color(muted).child(plan::took(end - agent.started_at)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(agent) = this.agents.iter().find(|agent| agent.id == id).cloned() {
                    this.shown = Some((cx.new(|cx| AgentPanel::inside(agent, cx)), true));
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn render_changes(&self, stage: &PlanStage, cx: &mut Context<Self>) -> AnyElement {
        if let Some(diff) = &self.diff {
            return diff.clone().into_any_element();
        }
        let theme = cx.theme();
        let changes = match &self.changes {
            // Nothing was made for it yet.
            _ if stage.repos.is_empty() => return empty("Nothing changed yet", cx),
            None => return empty("Reading the changes…", cx),
            Some(Err(e)) => {
                let error = alert("changes-error", IconName::CircleX, theme.danger, e.clone(), &[], cx);
                return scrolls("stage-changes", div().p_4().child(error));
            }
            Some(Ok(changes)) => changes,
        };
        let problem = changes.problem.clone().map(|text| {
            alert(
                "changes-problem",
                IconName::TriangleAlert,
                theme.warning,
                text,
                &names::of_changes(&changes.repos),
                cx,
            )
        });
        let repos: Vec<_> = changes.repos.iter().map(|repo| self.render_repo(repo, cx)).collect();
        if repos.is_empty() && problem.is_none() {
            return empty("Nothing changed", cx);
        }
        let refresh = stage.status.active().then(|| {
            h_flex().justify_end().child(
                Button::new("refresh-changes")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label("Refresh")
                    .on_click(cx.listener(|this, _, _, cx| this.read_changes(cx))),
            )
        });
        let column = v_flex().px_4().py_4().gap_4().max_w(rems(COLUMN));
        scrolls("stage-changes", column.children(refresh).children(problem).children(repos))
    }

    fn render_repo(&self, repo: &RepoChanges, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let head = h_flex()
            .gap_2()
            .px_3()
            .h_9()
            .text_sm()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(repo.name.clone()))
            .child(div().text_color(muted).child(flow::count(repo.files.len() + repo.more_files, "file")));
        let files: Vec<_> = repo
            .files
            .iter()
            .map(|file| {
                let (letter, change, color) = change_look(file.change, cx);
                let (of, path) = (repo.clone(), file.path.clone());
                h_flex()
                    .id(SharedString::from(format!("changed-{}-{path}", repo.name)))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("{path}, {change}"))
                    .tab_index(0)
                    .mx_1()
                    .px_2()
                    .h_7()
                    .gap_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(|s| s.border_color(theme.ring))
                    .hover(|s| s.bg(theme.list_hover))
                    .text_sm()
                    .child(div().flex_shrink_0().w_4().text_xs().text_color(color).child(letter))
                    .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                    .children(lines_changed(file, cx))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_diff(&of, &path, window, cx)))
            })
            .collect();
        let more = (repo.more_files > 0).then(|| {
            let text = format!("And {} more", flow::count(repo.more_files, "file"));
            div().px_3().py_1().text_sm().text_color(muted).child(text)
        });
        boxed(cx).child(head).child(v_flex().py_1().children(files).children(more)).into_any_element()
    }
}

/// Commits, by the start of their id.
pub(super) fn commit_list(commits: &[CommitInfo], cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().gap_0p5().text_sm().children(commits.iter().map(|commit| {
        h_flex()
            .gap_2()
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(plan::short(&commit.id).to_owned()),
            )
            .child(div().min_w_0().truncate().child(commit.title.clone()))
    }))
}

pub(super) fn scrolls(id: &'static str, content: Div) -> AnyElement {
    div()
        .size_full()
        .child(v_flex().id(id).size_full().overflow_y_scrollbar().child(content.w_full().flex_shrink_0()))
        .into_any_element()
}

fn empty(text: &'static str, cx: &App) -> AnyElement {
    h_flex()
        .size_full()
        .justify_center()
        .p_6()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

impl Render for StageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let view = v_flex().size_full().min_w_0().track_focus(&self.focus).bg(cx.theme().background);
        let Some(seen) = self.seen.clone() else { return view };
        let Some((plan, stage)) = self.plan() else { return view };
        let Seen { run, doing, .. } = &*seen;
        let about = [Some(doing.label()), seen.time.map(Span::text), Some(seen.spent.clone())];
        let about = about.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let title = plan::title(plan, &stage.id).to_owned();
        let header = detail_header(doing_icon(doing, cx).into_any_element(), title, about, cx);
        if let Some(form) = &self.form {
            let border = cx.theme().border;
            let form = div().flex_1().min_h_0().border_t_1().border_color(border).child(form.clone());
            return view.child(header).child(form);
        }
        let actions = self.render_actions(plan, stage, doing, cx);
        let menu = self.render_menu(plan, stage).map(|menu| div().flex_shrink_0().mt_neg_1().child(menu));
        // A stage without criteria has no tab for them.
        let criteria = plan.spec.stage(&stage.id).filter(|spec| !spec.criteria.is_empty());
        let mut names = vec![(Tab::Task, SharedString::from("Task"))];
        names.extend(criteria.map(|spec| (Tab::Criteria, criteria::tab(spec, stage))));
        names.extend(
            [(Tab::Checks, "Checks"), (Tab::Work, "Work"), (Tab::Changes, "Changes")]
                .map(|(tab, name)| (tab, name.into())),
        );
        let order: Vec<_> = names.iter().map(|(tab, _)| *tab).collect();
        // Its criteria may have gone while they were open: then it is the task.
        let current = order.iter().position(|tab| *tab == self.tab).unwrap_or_default();
        let tabs = TabBar::new("stage-tabs")
            .underline()
            .small()
            .px_4()
            .children(names.into_iter().map(|(_, name)| TabItem::new().label(name)))
            .selected_index(current)
            .on_click(cx.listener({
                let order = order.clone();
                move |this, ix: &usize, _, cx| this.set_tab(order[*ix], cx)
            }));
        let body = match order[current] {
            Tab::Criteria => match criteria {
                Some(spec) => criteria::stage_list(spec, stage, cx),
                None => div().into_any_element(),
            },
            Tab::Task => self.render_task(run, cx),
            Tab::Checks => self.render_checks(run, stage, cx),
            Tab::Work => self.render_work(stage, cx),
            Tab::Changes => self.render_changes(stage, cx),
        };
        view.child(header.children(menu))
            .children(actions)
            .child(tabs)
            .child(div().flex_1().min_h_0().child(body))
    }
}
