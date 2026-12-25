//! The drawing of what goes after what. Work comes from above.

use bc_domain::plan::StageRun;
use bc_proto::{
    AgentChoice, CheckState, OnDone, Plan, PlanRef, PlanStage, PlanStatus, ProjectConfig, Snapshot, Stage,
    StageId, StageKind, StageStatus, StepState, now,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::PlanPanel;
use crate::menus::closed_stage_menu;
use crate::model::checks;
use crate::model::plan::graph::{Graph, Line, Node, graph};
use crate::model::plan::{self};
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
/// The checks that a card lists. The rest are counted.
const CARD_CHECKS: usize = 3;

/// What a node says.
struct Card {
    icon: AnyElement,
    title: SharedString,
    doing: SharedString,
    /// The names in it.
    names: Vec<String>,
    time: Option<String>,
    /// Whether nothing happens in it, now or ever.
    quiet: bool,
    needs_user: bool,
    /// The branch of a stage, in bold.
    branch: Option<String>,
    /// Who does it, with the model and effort that the app knows.
    agent: Option<String>,
    /// The first checks of a stage, with their state.
    checks: Vec<CardCheck>,
    /// The checks that are not listed.
    more: usize,
    /// Whether the stage waits for the user's OK once its checks pass.
    waits: bool,
}

/// A check in a card.
struct CardCheck {
    name: SharedString,
    state: StepState,
    /// Its agent, with the model and effort that the app knows.
    about: Option<String>,
}

impl Card {
    /// The lines under the title, each of them `LINE` high.
    fn lines(&self) -> usize {
        1 + usize::from(self.branch.is_some())
            + usize::from(self.agent.is_some())
            + self.checks.len()
            + usize::from(self.more > 0)
    }

    /// The height that the card needs, and no less than `HEIGHT`.
    fn height(&self) -> f32 {
        (CHROME + TITLE + LINE * self.lines() as f32).max(HEIGHT)
    }
}

/// The agent as the app knows it, e.g. "claude · opus · high".
fn about(backend: Option<String>, model: Option<String>, effort: Option<String>) -> String {
    checks::choice(&AgentChoice { backend, model, effort })
}

/// The state of a check of a flow, as a step is shown.
fn check_state(state: CheckState) -> StepState {
    match state {
        CheckState::Pending => StepState::Pending,
        CheckState::Running => StepState::Running,
        CheckState::Passed => StepState::Done,
        CheckState::Failed | CheckState::Error => StepState::Failed,
    }
}

/// Who does a stage. The agent that ran it is what the app knows; before
/// that, the choice of the plan, of which only what is set is shown.
fn stage_agent(snapshot: &Snapshot, stage: &PlanStage, run: &StageRun) -> Option<String> {
    if run.kind == StageKind::Checkpoint {
        return None;
    }
    let (backend, model, effort) = match stage.agent.as_ref().and_then(|id| snapshot.agent(id)) {
        Some(agent) => (Some(agent.backend.clone()), agent.model.clone(), agent.effort.clone()),
        None => {
            let session = stage.session.as_ref().and_then(|id| snapshot.session(id));
            let model = session.and_then(|session| session.live.model.clone());
            (run.agent.backend.clone(), model.or(run.agent.model.clone()), run.agent.effort.clone())
        }
    };
    Some(about(backend, model, effort))
}

/// The checks of a stage: the live ones of its flow, else the ones it will run.
fn stage_checks(
    snapshot: &Snapshot,
    plan: &Plan,
    stage: &PlanStage,
    run: Option<&StageRun>,
) -> Vec<CardCheck> {
    let flow = snapshot.flow(&PlanRef::stage(&plan.id, &stage.id).flow());
    match flow.filter(|flow| !flow.checks.is_empty()) {
        Some(flow) => flow
            .checks
            .iter()
            .map(|check| CardCheck {
                name: check.name.clone().into(),
                state: check_state(check.state),
                about: check.agent.as_ref().and_then(|id| snapshot.agent(id)).map(|agent| {
                    about(Some(agent.backend.clone()), agent.model.clone(), agent.effort.clone())
                }),
            })
            .collect(),
        None => run
            .map(|run| {
                run.checks
                    .iter()
                    .flatten()
                    .map(|step| CardCheck {
                        name: step.name.clone().into(),
                        state: StepState::Pending,
                        about: Some(checks::choice(&step.choice)),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// A line under the title of a card.
fn line(child: impl IntoElement) -> impl IntoElement {
    h_flex().h(rems(LINE)).items_center().min_w_0().child(div().flex_1().min_w_0().truncate().child(child))
}

/// A check in a card: its state, its name and its agent.
fn check_line(check: CardCheck, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .h(rems(LINE))
        .gap_1p5()
        .items_center()
        .min_w_0()
        .text_xs()
        .child(div().flex_shrink_0().child(step_icon(check.state, cx)))
        .child(div().flex_shrink(1.).min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(check.name))
        .children(check.about.map(|about| div().flex_1().min_w_0().truncate().text_color(muted).child(about)))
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

impl PlanPanel {
    fn stage_card(&self, plan: &Plan, id: &str, cx: &App) -> Option<Card> {
        let stage = plan.stage(id)?;
        let core = self.core.read(cx);
        let snapshot = &core.snapshot;
        let doing = plan::doing(snapshot, plan, stage);
        let end = stage.ended_at.or_else(|| stage.status.active().then(now));
        let default = ProjectConfig::default();
        let config = core.config(plan.project).unwrap_or(&default);
        let run = plan::run(plan, id, snapshot.project(plan.project), config);
        let mut checks = stage_checks(snapshot, plan, stage, run.as_ref());
        let more = checks.len().saturating_sub(CARD_CHECKS);
        checks.truncate(CARD_CHECKS);
        Some(Card {
            icon: doing_icon(&doing, cx).into_any_element(),
            title: plan::title(plan, id).to_owned().into(),
            doing: doing.label().into(),
            names: vec![],
            time: stage.started_at.zip(end).map(|(start, end)| plan::took(end - start)),
            quiet: matches!(
                stage.status,
                StageStatus::Pending | StageStatus::Blocked | StageStatus::Cancelled
            ),
            needs_user: doing.needs_user(),
            branch: (!stage.branch.is_empty()).then(|| stage.branch.clone()),
            agent: run.as_ref().and_then(|run| stage_agent(snapshot, stage, run)),
            checks,
            more,
            waits: run.as_ref().is_some_and(|run| run.on_done == OnDone::Ask)
                && still_stops(snapshot, plan, stage),
        })
    }

    fn end_card(&self, plan: &Plan, cx: &App) -> Card {
        let failed = plan.failed_step().is_some();
        let state = match plan.status {
            PlanStatus::Done => StepState::Done,
            _ if failed => StepState::Failed,
            PlanStatus::Closing => StepState::Running,
            _ => StepState::Pending,
        };
        let repos: Vec<_> = plan.repos.iter().map(|repo| repo.name.clone()).collect();
        let doing = match plan.status {
            PlanStatus::Closing | PlanStatus::Done => plan::describe(&self.core.read(cx).snapshot, plan),
            _ => repos.join(", "),
        };
        Card {
            icon: step_icon(state, cx).into_any_element(),
            title: "All together".into(),
            doing: doing.into(),
            names: names::of_plan(plan).into_iter().map(str::to_owned).collect(),
            time: None,
            quiet: state == StepState::Pending,
            needs_user: failed || self.end_flow(cx).is_some(),
            branch: None,
            agent: None,
            checks: vec![],
            more: 0,
            waits: false,
        }
    }

    pub(super) fn render_graph(
        &self,
        plan: &Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let graph = graph(plan);
        let rem = window.rem_size();
        let size = |n: f32| rems(n).to_pixels(rem);
        let width = size(WIDTH);
        let x = move |at: f32| size(AROUND) + width * at;
        let cards: Vec<_> = graph
            .nodes
            .iter()
            .filter_map(|placed| {
                let card = match &placed.node {
                    Node::Stage(id) => self.stage_card(plan, id, cx),
                    Node::End => Some(self.end_card(plan, cx)),
                }?;
                Some((placed, card))
            })
            .collect();
        // Every card of a row is as high as the tallest of them.
        let mut heights = vec![size(HEIGHT); graph.rows];
        for (placed, card) in &cards {
            if let Some(height) = heights.get_mut(placed.row) {
                *height = (*height).max(size(card.height()));
            }
        }
        let mut tops = vec![size(AROUND)];
        for height in &heights {
            tops.push(tops[tops.len() - 1] + *height + size(BETWEEN));
        }
        let row = |ix: usize| tops[ix];
        let bottom = |ix: usize| tops[ix] + heights[ix];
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
            let height = heights[placed.row];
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
        for (placed, card) in cards {
            let selected = shown.as_ref() == Some(&placed.node);
            let node = self.render_node(&graph, &placed.node, card, selected, cx);
            nodes.push(
                div()
                    .absolute()
                    .left(x(placed.x) - width / 2.)
                    .top(row(placed.row))
                    .w(width)
                    .h(heights[placed.row])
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

    fn render_node(
        &self,
        graph: &Graph,
        node: &Node,
        card: Card,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let name = match node {
            Node::Stage(id) => format!("stage-{id}"),
            Node::End => "plan-end".into(),
        };
        let mut label = format!("{}, {}", card.title, card.doing);
        if card.waits {
            label.push_str(", waits for your OK before the next stage");
        }
        let names: Vec<_> = card.names.iter().map(|name| &**name).collect();
        let check_rows: Vec<AnyElement> =
            card.checks.into_iter().map(|check| check_line(check, cx)).collect();
        let (graph, here) = (graph.clone(), node.clone());
        let keys = cx.listener(move |this: &mut Self, event: &KeyDownEvent, window, cx| {
            let (right, down) = match event.keystroke.key.as_str() {
                "left" => (-1, 0),
                "right" => (1, 0),
                "up" => (0, -1),
                "down" => (0, 1),
                _ => return,
            };
            let Some(next) = graph.next(&here, right, down) else { return };
            cx.stop_propagation();
            if let Some(focus) = this.nodes.get(&key(next)) {
                window.focus(focus, cx);
            }
            if this.shown().is_some() {
                this.show(next, window, cx);
            }
        });
        let waits = card.waits.then(|| waiting(SharedString::from(format!("waits-{name}")), cx));
        let clicked = node.clone();
        let element =
            h_flex()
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
                    _ => card.icon,
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .justify_between()
                        .child(
                            div()
                                .line_clamp(2)
                                .text_ellipsis()
                                .text_sm()
                                .line_height(relative(1.3))
                                .font_weight(FontWeight::MEDIUM)
                                .when(card.quiet, |title| title.text_color(muted))
                                .child(card.title),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .text_xs()
                                .text_color(muted)
                                .child(
                                    h_flex()
                                        .h(rems(LINE))
                                        .gap_2()
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(names::stand_out(card.doing, &names, cx)),
                                        )
                                        .children(waits)
                                        .children(card.time.map(|time| div().flex_shrink_0().child(time))),
                                )
                                .children(card.branch.map(|branch| {
                                    line(names::stand_out(branch.clone(), &[branch.as_str()], cx))
                                }))
                                .children(card.agent.map(line))
                                .children(check_rows)
                                .when(card.more > 0, |v| v.child(line(format!("{} more", card.more)))),
                        ),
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
