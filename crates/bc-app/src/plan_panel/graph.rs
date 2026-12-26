//! The drawing of what goes after what. Work comes from above.

use std::rc::Rc;

use bc_domain::plan::StageRun;
use bc_proto::{
    AgentChoice, BackendInfo, Check, CheckState, Flow, Millis, OnDone, Plan, PlanRef, PlanStage, PlanStatus,
    ProjectConfig, Snapshot, Stage, StageId, StageKind, StageStatus, Step, StepState, now,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::PlanPanel;
use crate::core::Core;
use crate::menus::closed_stage_menu;
use crate::model::plan::graph::{Graph, Line, Node, graph};
use crate::model::plan::{self, Doing};
use crate::model::usage;
use crate::motion;
use crate::names;
use crate::state_icon::{doing_icon, step_icon};

const WIDTH: f32 = 14.;
/// The least height of a card: a title of two lines and one line under it.
const HEIGHT: f32 = 5.;
/// Between the rows, where the lines bend.
const BETWEEN: f32 = 3.;
const AROUND: f32 = 1.25;
/// The pieces that a curve is made of.
const PIECES: usize = 40;
/// One line under the title of a card.
const LINE: f32 = 1.25;
/// The padding and the border of a card, around its title.
const CHROME: f32 = 1.25;
/// The title of a card, of two lines.
const TITLE: f32 = 2.3;
/// The checks that a card lists, besides the ones that failed or run.
const CARD_CHECKS: usize = 3;

/// Everything that the panel shows of the state. It is worked out when the
/// state changes and not when the panel is drawn, which happens in each frame
/// of a scroll.
#[derive(PartialEq)]
pub(super) struct Seen {
    pub(super) plan: Rc<Plan>,
    pub(super) needs_user: bool,
    /// What the header says before the time that the plan takes.
    pub(super) facts: Vec<String>,
    /// What it says after it.
    pub(super) spent: String,
    /// The flow of the end, when it stopped because it needs the user, and
    /// whether the user decided about it.
    pub(super) end: Option<(Flow, bool)>,
    graph: Graph,
    /// Of the nodes of the graph, in their order.
    cards: Vec<Card>,
    /// The times that were shown: when one is another, it is drawn again.
    times: Vec<Option<String>>,
}

/// How long something takes, or took if it ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Span {
    pub(super) start: Millis,
    pub(super) end: Option<Millis>,
}

impl Span {
    pub(super) fn text(self) -> String {
        plan::took(self.end.unwrap_or_else(now) - self.start)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum CardIcon {
    Stage(Doing),
    End(StepState),
}

/// What a node says.
#[derive(Clone, PartialEq)]
struct Card {
    icon: CardIcon,
    title: SharedString,
    doing: SharedString,
    /// The names in it.
    names: Vec<String>,
    time: Option<Span>,
    /// Whether nothing happens in it, now or ever.
    quiet: bool,
    needs_user: bool,
    /// The branch of a stage.
    branch: Option<String>,
    /// Who does it, with its model and effort.
    agent: Option<String>,
    /// The checks that the card lists.
    checks: Vec<CardCheck>,
    /// The checks that it does not list.
    more: usize,
    /// Whether the stage waits for the user's OK once its checks pass.
    waits: bool,
}

/// A check in a card.
#[derive(Clone, PartialEq)]
struct CardCheck {
    name: SharedString,
    state: StepState,
    /// Its state in a word, for the screen readers.
    word: &'static str,
    /// Its agent, with its model and effort.
    about: Option<String>,
}

impl Card {
    /// The lines under the title, each `LINE` high.
    fn lines(&self) -> usize {
        1 + usize::from(self.branch.is_some())
            + usize::from(self.agent.is_some())
            + self.checks.len()
            + usize::from(self.more > 0)
    }

    /// The height that it needs.
    fn height(&self) -> f32 {
        height_of(self.lines())
    }

    fn label(&self) -> String {
        label(
            &self.title,
            &self.doing,
            self.branch.as_deref(),
            self.agent.as_deref(),
            &self.checks,
            self.more,
        )
    }
}

/// The height of a card with this many lines under its title.
fn height_of(lines: usize) -> f32 {
    (CHROME + TITLE + LINE * lines as f32).max(HEIGHT)
}

/// What a screen reader says of a card: the same as what it shows, with the
/// state of each check in a word.
fn label(
    title: &str,
    doing: &str,
    branch: Option<&str>,
    agent: Option<&str>,
    checks: &[CardCheck],
    more: usize,
) -> String {
    let mut parts = vec![title.to_owned(), doing.to_owned()];
    parts.extend(branch.map(|branch| format!("branch {branch}")));
    parts.extend(agent.map(|agent| format!("by {agent}")));
    for check in checks {
        parts.push(match &check.about {
            Some(about) => format!("check {}, {}, {about}", check.name, check.word),
            None => format!("check {}, {}", check.name, check.word),
        });
    }
    if more > 0 {
        parts.push(format!("{more} more checks"));
    }
    parts.join(", ")
}

/// The tops of rows of these heights, from the top of the graph: they are
/// `BETWEEN` apart, and there is one more top, for the bottom of the last row.
fn stack(heights: &[f32]) -> Vec<f32> {
    let mut tops = vec![AROUND];
    for height in heights {
        let top = tops[tops.len() - 1] + height + BETWEEN;
        tops.push(top);
    }
    tops
}

/// Where the checks that a card shows come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The flow of the stage, now.
    Live,
    /// What the flow had when the stage ended.
    Recorded,
    /// What the stage will run.
    Planned,
    /// Nothing was kept of what the stage ran: it is not known here.
    Unknown,
}

fn checks_source(status: StageStatus, live: bool, recorded: bool) -> Source {
    match status {
        _ if live => Source::Live,
        _ if recorded => Source::Recorded,
        StageStatus::Pending | StageStatus::Preparing | StageStatus::Running | StageStatus::Blocked => {
            Source::Planned
        }
        _ => Source::Unknown,
    }
}

/// The checks that a card lists: every one that failed or runs, then the first
/// of the others up to `CARD_CHECKS`. The rest are counted.
fn listed(checks: Vec<CardCheck>) -> (Vec<CardCheck>, usize) {
    let urgent = |check: &CardCheck| matches!(check.state, StepState::Failed | StepState::Running);
    let mut room = CARD_CHECKS.saturating_sub(checks.iter().filter(|check| urgent(check)).count());
    let keep: Vec<bool> = checks
        .iter()
        .map(|check| {
            if urgent(check) {
                true
            } else if room > 0 {
                room -= 1;
                true
            } else {
                false
            }
        })
        .collect();
    let more = keep.iter().filter(|keep| !**keep).count();
    let shown = checks.into_iter().zip(keep).filter_map(|(check, keep)| keep.then_some(check)).collect();
    (shown, more)
}

fn check_state(state: CheckState) -> StepState {
    match state {
        CheckState::Pending => StepState::Pending,
        CheckState::Running => StepState::Running,
        CheckState::Passed => StepState::Done,
        CheckState::Failed | CheckState::Error => StepState::Failed,
    }
}

fn check_word(state: CheckState) -> &'static str {
    match state {
        CheckState::Pending => "pending",
        CheckState::Running => "running",
        CheckState::Passed => "passed",
        CheckState::Failed => "failed",
        CheckState::Error => "could not check",
    }
}

/// Who runs, e.g. "codex · gpt-5 · high". A value that nothing sets is the
/// default of the backend, when the app knows it; otherwise it says so.
fn describe(backend: &str, model: Option<&str>, effort: Option<&str>, info: Option<&BackendInfo>) -> String {
    let default_model = info.and_then(|info| info.default_model.as_deref());
    let default_effort = info.and_then(|info| info.default_effort.as_deref());
    // "claude · opus-5-6": the backend is said once, so that the effort fits.
    let short = |model: &str| {
        let rest = model.strip_prefix(backend).and_then(|rest| rest.strip_prefix('-'));
        rest.unwrap_or(model).to_owned()
    };
    // Said once when neither is set.
    let both = model.is_none() && effort.is_none() && default_model.is_some() && default_effort.is_some();
    let model = match (model, default_model) {
        (Some(model), _) => short(model),
        (None, Some(default)) if both => short(default),
        (None, Some(default)) => format!("{} (default)", short(default)),
        (None, None) => "default model".to_owned(),
    };
    let effort = match (effort, default_effort) {
        (Some(effort), _) => Some(effort.to_owned()),
        (None, Some(default)) => Some(format!("{default} (default)")),
        (None, None) => None,
    };
    [Some(backend.to_owned()), Some(model), effort].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn backend_info<'a>(backends: &'a [BackendInfo], backend: &str) -> Option<&'a BackendInfo> {
    backends.iter().find(|info| info.name == backend)
}

/// What the plan says a step runs. Without a backend, it is `claude`.
fn planned_about(choice: &AgentChoice, backends: &[BackendInfo]) -> String {
    let backend = choice.backend.as_deref().unwrap_or("claude");
    describe(backend, choice.model.as_deref(), choice.effort.as_deref(), backend_info(backends, backend))
}

/// Who does a stage. What does it is what the app knows: its agent, else the
/// model of its session, else what the plan says.
fn stage_agent(
    snapshot: &Snapshot,
    backends: &[BackendInfo],
    stage: &PlanStage,
    run: &StageRun,
) -> Option<String> {
    if run.kind == StageKind::Checkpoint {
        return None;
    }
    let (backend, model, effort) = match stage.agent.as_ref().and_then(|id| snapshot.agent(id)) {
        Some(agent) => {
            let model = agent.model.clone().or(agent.used_model.clone());
            (agent.backend.clone(), model, agent.effort.clone())
        }
        None => {
            let session = stage.session.as_ref().and_then(|id| snapshot.session(id));
            let live = session.and_then(|session| session.live.model.clone());
            let backend = run.agent.backend.clone().unwrap_or_else(|| "claude".into());
            (backend, live.or(run.agent.model.clone()), run.agent.effort.clone())
        }
    };
    let info = backend_info(backends, &backend);
    Some(describe(&backend, model.as_deref(), effort.as_deref(), info))
}

/// A check that ran: with the agent that ran it, else with what the plan says
/// for the step of its name.
fn ran_check(snapshot: &Snapshot, backends: &[BackendInfo], check: &Check, planned: &[&Step]) -> CardCheck {
    let about = match check.agent.as_ref().and_then(|id| snapshot.agent(id)) {
        Some(agent) => {
            let model = agent.model.as_deref().or(agent.used_model.as_deref());
            let info = backend_info(backends, &agent.backend);
            Some(describe(&agent.backend, model, agent.effort.as_deref(), info))
        }
        None => planned
            .iter()
            .find(|step| step.name == check.name)
            .map(|step| planned_about(&step.choice, backends)),
    };
    CardCheck {
        name: check.name.clone().into(),
        state: check_state(check.state),
        word: check_word(check.state),
        about,
    }
}

/// The checks of a stage that a card shows, from where they come from.
fn stage_checks(
    snapshot: &Snapshot,
    backends: &[BackendInfo],
    plan: &Plan,
    stage: &PlanStage,
    run: Option<&StageRun>,
) -> Vec<CardCheck> {
    let planned: Vec<&Step> = run.map(|run| run.checks.iter().flatten().collect()).unwrap_or_default();
    let live = snapshot.flow(&PlanRef::stage(&plan.id, &stage.id).flow()).map(|flow| flow.checks.as_slice());
    let live = live.filter(|checks| !checks.is_empty());
    match checks_source(stage.status, live.is_some(), !stage.checks.is_empty()) {
        Source::Live => {
            live.into_iter().flatten().map(|check| ran_check(snapshot, backends, check, &planned)).collect()
        }
        Source::Recorded => {
            stage.checks.iter().map(|check| ran_check(snapshot, backends, check, &planned)).collect()
        }
        Source::Planned => planned
            .iter()
            .map(|step| CardCheck {
                name: step.name.clone().into(),
                state: StepState::Pending,
                word: "pending",
                about: Some(planned_about(&step.choice, backends)),
            })
            .collect(),
        Source::Unknown => vec![],
    }
}

/// A line under the title of a card.
fn line(child: impl IntoElement, color: Hsla) -> Div {
    h_flex()
        .h(rems(LINE))
        .items_center()
        .min_w_0()
        .text_xs()
        .text_color(color)
        .child(div().flex_1().min_w_0().overflow_hidden().truncate().child(child))
}

/// A check in a card: its state and its name. Its agent is in the label.
fn check_line(check: &CardCheck, cx: &App) -> AnyElement {
    h_flex()
        .h(rems(LINE))
        .gap_1p5()
        .items_center()
        .min_w_0()
        .text_xs()
        .child(div().flex_shrink_0().child(step_icon(check.state, cx)))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(check.name.clone()),
        )
        .into_any_element()
}

/// The least that a view has to move for something to be seen in it.
fn moved(offset: Point<Pixels>, target: Bounds<Pixels>, view: Size<Pixels>) -> Point<Pixels> {
    let along = |offset: Pixels, start: Pixels, end: Pixels, view: Pixels| {
        offset.min(view - end).max(-start).min(px(0.))
    };
    point(
        along(offset.x, target.left(), target.right(), view.width),
        along(offset.y, target.top(), target.bottom(), view.height),
    )
}

/// The id of a node among the focus handles.
fn key(node: &Node) -> StageId {
    match node {
        Node::Stage(id) => id.clone(),
        Node::End => StageId::new(),
    }
}

impl Seen {
    /// With the plan of `before` if it is still the same: it can be long.
    pub(super) fn new(plan: &Plan, before: Option<&Seen>, core: &Core) -> Self {
        let snapshot = &core.snapshot;
        let plan = match before {
            Some(before) if *before.plan == *plan => before.plan.clone(),
            _ => Rc::new(plan.clone()),
        };
        let mut facts = vec![plan::describe(snapshot, &plan)];
        if plan.status != PlanStatus::Done && plan.spec.defaults.on_done == Some(OnDone::Ask) {
            facts.push("Each stage waits for your OK".to_owned());
        }
        let end = PlanRef { plan: plan.id.clone(), stage: None };
        let end = snapshot.flow(&end.flow()).filter(|flow| flow.needs_user()).cloned();
        let end = end.map(|flow| {
            let decided = core.is_decided(&flow);
            (flow, decided)
        });
        let mut graph = graph(&plan);
        let mut cards = Vec::with_capacity(graph.nodes.len());
        graph.nodes.retain(|placed| {
            let card = match &placed.node {
                Node::Stage(id) => stage_card(&plan, id, core),
                Node::End => Some(end_card(&plan, end.is_some(), core)),
            };
            let there = card.is_some();
            cards.extend(card);
            there
        });
        let mut seen = Self {
            needs_user: plan::needs_user(snapshot, &plan),
            facts,
            spent: usage::line(&usage::of_plan(snapshot, &plan.id)),
            end,
            graph,
            cards,
            times: vec![],
            plan,
        };
        seen.times = std::iter::once(seen.time())
            .chain(seen.cards.iter().map(|card| card.time))
            .map(|time| time.map(Span::text))
            .collect();
        seen
    }

    /// How long the plan takes.
    pub(super) fn time(&self) -> Option<Span> {
        self.plan.started_at.map(|start| Span { start, end: self.plan.ended_at })
    }
}

fn stage_card(plan: &Plan, id: &str, core: &Core) -> Option<Card> {
    let stage = plan.stage(id)?;
    let snapshot = &core.snapshot;
    let doing = plan::doing(snapshot, plan, stage);
    // One that neither ended nor works has no time to show.
    let time = stage.started_at.filter(|_| stage.ended_at.is_some() || stage.status.active());
    let default = ProjectConfig::default();
    let config = core.config(plan.project).unwrap_or(&default);
    let run = plan::run(plan, id, snapshot.project(plan.project), config);
    let (checks, more) = listed(stage_checks(snapshot, &core.backends, plan, stage, run.as_ref()));
    Some(Card {
        icon: CardIcon::Stage(doing.clone()),
        title: plan::title(plan, id).to_owned().into(),
        doing: doing.label().into(),
        names: vec![],
        time: time.map(|start| Span { start, end: stage.ended_at }),
        quiet: matches!(stage.status, StageStatus::Pending | StageStatus::Blocked | StageStatus::Cancelled),
        needs_user: doing.needs_user(),
        branch: (!stage.branch.is_empty()).then(|| stage.branch.clone()),
        agent: run.as_ref().and_then(|run| stage_agent(snapshot, &core.backends, stage, run)),
        checks,
        more,
        waits: run.as_ref().is_some_and(|run| run.on_done == OnDone::Ask)
            && still_stops(snapshot, plan, stage),
    })
}

fn end_card(plan: &Plan, stopped: bool, core: &Core) -> Card {
    let failed = plan.failed_step().is_some();
    let state = match plan.status {
        PlanStatus::Done => StepState::Done,
        _ if failed => StepState::Failed,
        PlanStatus::Closing => StepState::Running,
        _ => StepState::Pending,
    };
    let repos: Vec<_> = plan.repos.iter().map(|repo| repo.name.clone()).collect();
    let doing = match plan.status {
        PlanStatus::Closing | PlanStatus::Done => plan::describe(&core.snapshot, plan),
        _ => repos.join(", "),
    };
    Card {
        icon: CardIcon::End(state),
        title: "All together".into(),
        doing: doing.into(),
        names: names::of_plan(plan).into_iter().map(str::to_owned).collect(),
        time: None,
        quiet: state == StepState::Pending,
        needs_user: failed || stopped,
        branch: None,
        agent: None,
        checks: vec![],
        more: 0,
        waits: false,
    }
}

/// The graph of a panel, as a view of its own. What is beside it draws the
/// panel again in each frame of a scroll: the graph, which has a card for each
/// stage, is then the same as in the last one.
pub struct GraphView {
    panel: WeakEntity<PlanPanel>,
    #[cfg(test)]
    pub draws: usize,
    _subscription: Subscription,
}

impl GraphView {
    pub(super) fn new(panel: &Entity<PlanPanel>, cx: &mut Context<Self>) -> Self {
        Self {
            panel: panel.downgrade(),
            #[cfg(test)]
            draws: 0,
            // A panel that shows something else does not draw its children again.
            _subscription: cx.observe(panel, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for GraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        // Fails when the tab is closing.
        let graph = self.panel.update(cx, |panel, cx| panel.render_graph(window, cx));
        graph.unwrap_or_else(|_| div().into_any_element())
    }
}

impl PlanPanel {
    fn render_graph(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(seen) = &self.seen else { return div().into_any_element() };
        let Seen { plan, graph, cards, .. } = &**seen;
        let rem = window.rem_size();
        let size = |n: f32| rems(n).to_pixels(rem);
        let width = size(WIDTH);
        let x = move |at: f32| size(AROUND) + width * at;
        // Every card of a row is as high as the tallest of them.
        let mut heights = vec![HEIGHT; graph.rows];
        for (placed, card) in graph.nodes.iter().zip(cards) {
            if let Some(height) = heights.get_mut(placed.row) {
                *height = height.max(card.height());
            }
        }
        let tops = stack(&heights);
        let row = |ix: usize| size(tops[ix]);
        let bottom = |ix: usize| size(tops[ix] + heights[ix]);
        let whole = (x(graph.width) + size(AROUND), row(graph.rows) - size(BETWEEN) + size(AROUND));
        let shown = self.shown();

        let mut lines = vec![];
        for line in &graph.lines {
            let done = match &line.from {
                Node::Stage(id) => plan.stage(id).is_some_and(|s| s.status == StageStatus::Done),
                Node::End => false,
            };
            let id = SharedString::from(format!("line-{}-{}", key(&line.from), key(&line.to)));
            let progress = motion::toggle(id, done, window, cx);
            let near = shown.as_ref().is_some_and(|node| line.from == *node || line.to == *node);
            lines.push((way(line, x, row, bottom), progress, near));
        }
        let theme = cx.theme();
        let (plain, near, done) =
            (theme.muted_foreground.opacity(0.35), theme.muted_foreground, theme.success);
        let chosen = graph.nodes.iter().find(|placed| shown.as_ref() == Some(&placed.node)).map(|placed| {
            let (at, around) = (point(x(placed.x) - width / 2., row(placed.row)), size(AROUND));
            let height = size(heights[placed.row]);
            Bounds::new(at, gpui_kit::size(width, height)).extend(Edges::all(around))
        });
        let (reveal, scroll) = (self.reveal.clone(), self.scroll.clone());
        // Measures of the drawing, so in pixels.
        let drawing = canvas(
            // Here it is known how much of the graph is seen.
            move |_, window, _| {
                if reveal.take()
                    && let Some(chosen) = chosen
                {
                    scroll.set_offset(moved(scroll.offset(), chosen, scroll.bounds().size));
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            move |bounds, _, window, _| {
                for (points, progress, is_near) in lines {
                    let color = if is_near { near } else { plain };
                    draw(&points, 1., px(1.5), color, bounds.origin, window);
                    if progress > 0. {
                        draw(&points, progress, px(2.), done, bounds.origin, window);
                    }
                }
            },
        );
        let mut nodes = vec![];
        for (placed, card) in graph.nodes.iter().zip(cards) {
            let selected = shown.as_ref() == Some(&placed.node);
            let node = self.render_node(&placed.node, card, selected, cx);
            nodes.push(
                div()
                    .absolute()
                    .left(x(placed.x) - width / 2.)
                    .top(row(placed.row))
                    .w(width)
                    .h(size(heights[placed.row]))
                    .child(node),
            );
        }
        let content = div()
            .relative()
            .flex_shrink_0()
            .w(whole.0)
            .h(whole.1)
            .child(drawing.absolute().inset_0().size_full())
            .children(nodes);
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("plan-graph")
                    .test_support()
                    .aria_label("Stages of the plan")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_start()
                            .justify_center()
                            // As wide as the tab, or as the graph if it needs more.
                            .w(whole.0)
                            .min_w_full()
                            .child(content),
                    ),
            )
            .scrollbar(&self.scroll, component::scroll::ScrollbarAxis::Both)
            .into_any_element()
    }

    fn render_node(&self, node: &Node, card: &Card, selected: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let name = match node {
            Node::Stage(id) => format!("stage-{id}"),
            Node::End => "plan-end".into(),
        };
        let mut label = card.label();
        if card.waits {
            label.push_str(", waits for your OK before the next stage");
        }
        let names: Vec<_> = card.names.iter().map(|name| &**name).collect();
        let check_rows: Vec<AnyElement> = card.checks.iter().map(|check| check_line(check, cx)).collect();
        let here = node.clone();
        let keys = cx.listener(move |this: &mut Self, event: &KeyDownEvent, window, cx| {
            let (right, down) = match event.keystroke.key.as_str() {
                "left" => (-1, 0),
                "right" => (1, 0),
                "up" => (0, -1),
                "down" => (0, 1),
                _ => return,
            };
            let next = this.seen.as_ref().and_then(|seen| seen.graph.next(&here, right, down)).cloned();
            let Some(next) = next else { return };
            cx.stop_propagation();
            if let Some(focus) = this.nodes.get(&key(&next)) {
                window.focus(focus, cx);
            }
            if this.shown().is_some() {
                this.show(&next, window, cx);
            }
        });
        let waits = card.waits.then(|| waiting(SharedString::from(format!("waits-{name}")), cx));
        let clicked = node.clone();
        let element = h_flex()
            .id(SharedString::from(name))
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .aria_selected(selected)
            .when_some(self.nodes.get(&key(node)), |card, focus| card.track_focus(focus))
            .tab_index(0)
            .size_full()
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(match (selected, card.needs_user) {
                (true, _) => theme.ring,
                (false, true) => theme.warning.opacity(0.6),
                (false, false) => theme.border,
            })
            .bg(if selected { theme.accent } else { theme.background })
            .when(!selected, |card| card.hover(|s| s.bg(theme.list_hover)))
            .focus_visible(|s| s.border_color(theme.ring))
            .child(div().flex_shrink_0().mt(rems(0.15)).child(match node {
                Node::End if card.quiet => {
                    Icon::new(IconName::GitMerge).small().text_color(muted).into_any_element()
                }
                _ => match &card.icon {
                    CardIcon::Stage(doing) => doing_icon(doing, cx).into_any_element(),
                    CardIcon::End(state) => step_icon(*state, cx).into_any_element(),
                },
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        div()
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_sm()
                            .line_height(relative(1.3))
                            .font_weight(FontWeight::MEDIUM)
                            .when(card.quiet, |title| title.text_color(muted))
                            .child(card.title.clone()),
                    )
                    .child(
                        h_flex()
                            .h(rems(LINE))
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .text_color(muted)
                            .child(div().flex_1().min_w_0().truncate().child(names::stand_out(
                                card.doing.clone(),
                                &names,
                                cx,
                            )))
                            .children(waits)
                            .children(card.time.map(|time| div().flex_shrink_0().child(time.text()))),
                    )
                    .children(
                        card.branch
                            .clone()
                            .map(|branch| line(div().font_weight(FontWeight::BOLD).child(branch), muted)),
                    )
                    .children(card.agent.clone().map(|agent| line(agent, muted)))
                    .children(check_rows)
                    .when(card.more > 0, |v| v.child(line(format!("{} more", card.more), muted))),
            )
            .overflow_hidden()
            .on_key_down(keys)
            .on_click(cx.listener(move |this, _, window, cx| this.show(&clicked, window, cx)));
        match node {
            Node::Stage(id) => {
                let work = PlanRef::stage(&self.plan, id);
                let menu = move |menu, window: &mut Window, cx: &mut Context<_>| {
                    closed_stage_menu(menu, &work, window, cx)
                };
                element.context_menu(menu).into_any_element()
            }
            Node::End => element.into_any_element(),
        }
    }
}

/// Whether a stage still has to stop for the user's OK: not when it is over,
/// cancelled, or already waiting for it.
fn still_stops(snapshot: &Snapshot, plan: &Plan, stage: &PlanStage) -> bool {
    let waiting = snapshot
        .flow(&PlanRef::stage(&plan.id, &stage.id).flow())
        .is_some_and(|flow| flow.stage == Stage::Approval);
    !matches!(stage.status, StageStatus::Done | StageStatus::Cancelled) && !waiting
}

/// The mark of a stage that waits for the user's OK once its checks pass.
fn waiting(id: SharedString, cx: &App) -> AnyElement {
    let hint: SharedString = "Waits for your OK before the next stage".into();
    div()
        .id(id)
        .flex_shrink_0()
        .child(Icon::new(IconName::CirclePause).xsmall().text_color(cx.theme().muted_foreground))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
        .into_any_element()
}

/// The points of a line, from the bottom of a node to the top of another one.
fn way(
    line: &Line,
    x: impl Fn(f32) -> Pixels,
    row: impl Fn(usize) -> Pixels,
    bottom: impl Fn(usize) -> Pixels,
) -> Vec<Point<Pixels>> {
    let mut points = vec![];
    for (ix, at) in line.xs.windows(2).enumerate() {
        let from = point(x(at[0]), bottom(line.row + ix));
        let to = point(x(at[1]), row(line.row + ix + 1));
        // The rest of a row that it only crosses is straight.
        points.extend((0..=PIECES).map(|piece| {
            let t = piece as f32 / PIECES as f32;
            let bend = t * t * (3. - 2. * t);
            point(from.x + (to.x - from.x) * bend, from.y + (to.y - from.y) * t)
        }));
    }
    points
}

/// Draws the first part of a line.
fn draw(
    points: &[Point<Pixels>],
    part: f32,
    width: Pixels,
    color: Hsla,
    origin: Point<Pixels>,
    window: &mut Window,
) {
    let Some(first) = points.first() else { return };
    let last = part * (points.len() - 1) as f32;
    let mut path = PathBuilder::stroke(width);
    path.move_to(*first + origin);
    for point in &points[1..=(last as usize).min(points.len() - 1)] {
        path.line_to(*point + origin);
    }
    if let Some(next) = points.get(last as usize + 1) {
        let before = points[last as usize];
        path.line_to(before + (*next - before) * last.fract() + origin);
    }
    // Fails for a line without a length, of which there is nothing to see.
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::moved;

    #[test]
    fn a_view_moves_only_as_much_as_it_needs() {
        let view = size(px(100.), px(100.));
        let at = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(40.), px(20.)));
        let offset = |x: f32, y: f32| point(px(x), px(y));
        assert_eq!(moved(offset(0., 0.), at(10., 10.), view), offset(0., 0.));
        assert_eq!(moved(offset(0., 0.), at(80., 10.), view), offset(-20., 0.));
        assert_eq!(moved(offset(-90., -90.), at(80., 50.), view), offset(-80., -50.));
        // What does not fit is seen from its start.
        assert_eq!(moved(offset(0., 0.), at(80., 10.), size(px(30.), px(100.))), offset(-80., 0.));
    }
}

#[cfg(test)]
mod card_tests {
    use bc_domain::plan::StageRun;
    use bc_proto::{
        Activity, AgentChoice, AgentStatus, BackendInfo, Check, CheckState, Executor, OnDone, PlanStage,
        Snapshot, StageKind, StageStatus, Step, StepKind, StepState, TestsBy,
    };

    use super::{
        AROUND, BETWEEN, CHROME, CardCheck, HEIGHT, LINE, Source, TITLE, checks_source, describe, height_of,
        label, listed, ran_check, stack, stage_agent,
    };
    use crate::model::tests::{agent, session};

    fn info(name: &str, model: Option<&str>, effort: Option<&str>) -> BackendInfo {
        BackendInfo {
            name: name.into(),
            models: vec![],
            default_model: model.map(Into::into),
            efforts: vec![],
            default_effort: effort.map(Into::into),
            spec: None,
        }
    }

    fn shown(state: StepState, name: &str) -> CardCheck {
        CardCheck { name: name.to_owned().into(), state, word: "x", about: None }
    }

    fn step(name: &str, choice: AgentChoice) -> Step {
        Step { name: name.into(), kind: StepKind::Custom, prompt: String::new(), edits: false, choice }
    }

    fn run(kind: StageKind, agent: AgentChoice, checks: Vec<Vec<Step>>) -> StageRun {
        StageRun {
            id: "s".into(),
            title: "t".into(),
            kind,
            prompt: String::new(),
            folders: vec![],
            commit: Default::default(),
            executor: Executor::Headless,
            agent,
            checks,
            on_done: OnDone::default(),
            max_rounds: 2,
            permission_mode: String::new(),
            compact_above: None,
            tests_by: TestsBy::default(),
        }
    }

    fn stage(agent: Option<&str>, session: Option<&str>) -> PlanStage {
        PlanStage {
            id: "s".into(),
            status: StageStatus::Done,
            agent: agent.map(Into::into),
            session: session.map(Into::into),
            ..Default::default()
        }
    }

    #[test]
    fn rows_are_as_high_as_their_cards_and_do_not_touch() {
        let tops = stack(&[5., 8.]);
        assert_eq!(tops, [AROUND, AROUND + 5. + BETWEEN, AROUND + 5. + BETWEEN + 8. + BETWEEN]);
        // A card ends above the next row, with the room where the lines bend.
        assert!(tops[0] + 5. + BETWEEN <= tops[1] && tops[1] + 8. + BETWEEN <= tops[2]);
    }

    #[test]
    fn a_card_is_as_high_as_its_lines() {
        assert_eq!(height_of(1), HEIGHT);
        assert_eq!(height_of(7), CHROME + TITLE + LINE * 7.);
        assert!(height_of(7) > height_of(4));
    }

    #[test]
    fn a_failed_or_running_check_is_always_listed() {
        let checks = vec![
            shown(StepState::Pending, "a"),
            shown(StepState::Pending, "b"),
            shown(StepState::Pending, "c"),
            shown(StepState::Pending, "d"),
            shown(StepState::Failed, "e"),
        ];
        let (listed_checks, more) = listed(checks);
        let names: Vec<_> = listed_checks.iter().map(|check| check.name.to_string()).collect();
        assert_eq!(names, ["a", "b", "e"]);
        assert_eq!(more, 2);

        // Even past the room for the others.
        let mut checks: Vec<_> = (0..5).map(|ix| shown(StepState::Running, &ix.to_string())).collect();
        checks.push(shown(StepState::Pending, "z"));
        let (listed_checks, more) = listed(checks);
        assert_eq!(listed_checks.len(), 5);
        assert_eq!(more, 1);
    }

    #[test]
    fn a_stage_without_its_checks_shows_none_unless_it_has_not_run() {
        assert_eq!(checks_source(StageStatus::Done, false, false), Source::Unknown);
        assert_eq!(checks_source(StageStatus::Failed, false, false), Source::Unknown);
        assert_eq!(checks_source(StageStatus::Done, false, true), Source::Recorded);
        assert_eq!(checks_source(StageStatus::Running, true, false), Source::Live);
        assert_eq!(checks_source(StageStatus::Running, true, true), Source::Live);
        assert_eq!(checks_source(StageStatus::Pending, false, false), Source::Planned);
    }

    #[test]
    fn what_nothing_sets_is_the_default_of_the_backend() {
        let codex = info("codex", Some("gpt-5"), Some("medium"));
        assert_eq!(
            describe("codex", Some("gpt-5-codex"), Some("high"), Some(&codex)),
            "codex · gpt-5-codex · high"
        );
        assert_eq!(describe("codex", None, None, Some(&codex)), "codex · gpt-5 · medium (default)");
        assert_eq!(
            describe("claude", Some("claude-opus-5-6"), Some("high"), None),
            "claude · opus-5-6 · high"
        );
        assert_eq!(describe("claude", None, None, None), "claude · default model");
    }

    #[test]
    fn the_model_of_a_stage_is_the_one_that_ran_it_then_the_plan() {
        let backends = [info("claude", None, None), info("codex", Some("gpt-5"), Some("medium"))];
        let mut snapshot = Snapshot::default();
        // An agent that was given a model.
        let mut given = agent("given", None, AgentStatus::Done);
        (given.backend, given.model, given.effort) = ("codex".into(), Some("gpt-5-codex".into()), None);
        // An agent whose backend reported the model that it used.
        let mut used = agent("used", None, AgentStatus::Done);
        (used.backend, used.model, used.used_model) = ("codex".into(), None, Some("gpt-5-mini".into()));
        used.effort = Some("low".into());
        snapshot.agents.extend([given, used]);
        // A session that reports its model while it works.
        let mut live = session("sess", 1, Activity::Working);
        live.live.model = Some("claude-sonnet-5-6".into());
        snapshot.sessions.push(live);

        let planned = AgentChoice { backend: Some("codex".into()), model: None, effort: Some("high".into()) };
        let plan = run(StageKind::Task, planned, vec![]);
        let about = |stage: &PlanStage| stage_agent(&snapshot, &backends, stage, &plan);
        assert_eq!(
            about(&stage(Some("given"), None)).as_deref(),
            Some("codex · gpt-5-codex · medium (default)")
        );
        assert_eq!(about(&stage(Some("used"), None)).as_deref(), Some("codex · gpt-5-mini · low"));
        assert_eq!(about(&stage(None, Some("sess"))).as_deref(), Some("codex · claude-sonnet-5-6 · high"));
        assert_eq!(about(&stage(None, None)).as_deref(), Some("codex · gpt-5 (default) · high"));

        let checkpoint = run(StageKind::Checkpoint, AgentChoice::default(), vec![]);
        assert_eq!(stage_agent(&snapshot, &backends, &stage(None, None), &checkpoint), None);
    }

    #[test]
    fn a_check_that_ran_says_the_agent_that_ran_it() {
        let backends = [info("claude", Some("sonnet"), None)];
        let mut snapshot = Snapshot::default();
        let mut reviewer = agent("rev", None, AgentStatus::Done);
        (reviewer.backend, reviewer.model, reviewer.effort) = ("claude".into(), None, Some("high".into()));
        snapshot.agents.push(reviewer);
        let planned = [&step("review", AgentChoice::default())];
        let check = |name: &str, agent: Option<&str>| Check {
            name: name.into(),
            group: 0,
            agent: agent.map(Into::into),
            state: CheckState::Passed,
            summary: None,
            findings: vec![],
            unread: vec![],
            denied: vec![],
        };
        let ran = ran_check(&snapshot, &backends, &check("review", Some("rev")), &planned);
        assert_eq!(ran.about.as_deref(), Some("claude · sonnet (default) · high"));
        assert_eq!((ran.state, ran.word), (StepState::Done, "passed"));
        // Without an agent, what the plan says for the step of its name.
        let planned_only = ran_check(&snapshot, &backends, &check("review", None), &planned);
        assert_eq!(planned_only.about.as_deref(), Some("claude · sonnet (default)"));
    }

    #[test]
    fn the_label_says_what_the_card_shows() {
        let checks = vec![
            CardCheck {
                name: "review".into(),
                state: StepState::Running,
                word: "running",
                about: Some("claude · opus".into()),
            },
            CardCheck { name: "lint".into(), state: StepState::Failed, word: "failed", about: None },
        ];
        let text = label(
            "Show the totals",
            "Working",
            Some("wip/cart-totals-web"),
            Some("claude · sonnet"),
            &checks,
            2,
        );
        assert_eq!(
            text,
            "Show the totals, Working, branch wip/cart-totals-web, by claude · sonnet, \
             check review, running, claude · opus, check lint, failed, 2 more checks"
        );
    }
}
