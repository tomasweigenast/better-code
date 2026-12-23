//! The drawing of what goes after what. Work comes from above.

use bc_proto::{Plan, PlanRef, PlanStatus, StageId, StageStatus, StepState, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::PlanPanel;
use crate::menus::closed_stage_menu;
use crate::model::plan::graph::{Graph, Line, Node, graph};
use crate::model::plan::{self};
use crate::motion;
use crate::names;
use crate::state_icon::{doing_icon, step_icon};

const WIDTH: f32 = 14.;
/// Room for a title of two lines.
const HEIGHT: f32 = 5.;
/// Between the rows, where the lines bend.
const BETWEEN: f32 = 3.;
const AROUND: f32 = 1.25;
/// The pieces that a curve is made of.
const PIECES: usize = 40;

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
        let doing = plan::doing(&self.core.read(cx).snapshot, plan, stage);
        let end = stage.ended_at.or_else(|| stage.status.active().then(now));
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
        let (width, height) = (size(WIDTH), size(HEIGHT));
        let row = move |ix: usize| size(AROUND) + (height + size(BETWEEN)) * ix as f32;
        let x = move |at: f32| size(AROUND) + width * at;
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
            lines.push((way(line, x, row, height), progress, near));
        }
        let theme = cx.theme();
        let (plain, near, done) =
            (theme.muted_foreground.opacity(0.35), theme.muted_foreground, theme.success);
        let chosen = graph.nodes.iter().find(|placed| shown.as_ref() == Some(&placed.node)).map(|placed| {
            let (at, around) = (point(x(placed.x) - width / 2., row(placed.row)), size(AROUND));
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
        for placed in &graph.nodes {
            let card = match &placed.node {
                Node::Stage(id) => self.stage_card(plan, id, cx),
                Node::End => Some(self.end_card(plan, cx)),
            };
            let Some(card) = card else { continue };
            let selected = shown.as_ref() == Some(&placed.node);
            let node = self.render_node(&graph, &placed.node, card, selected, cx);
            nodes.push(
                div()
                    .absolute()
                    .left(x(placed.x) - width / 2.)
                    .top(row(placed.row))
                    .w(width)
                    .h(height)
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
        let label = format!("{}, {}", card.title, card.doing);
        let names: Vec<_> = card.names.iter().map(|name| &**name).collect();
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
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(muted)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(names::stand_out(card.doing, &names, cx)),
                            )
                            .children(card.time.map(|time| div().flex_shrink_0().child(time))),
                    ),
            )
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

/// The points of a line, from the bottom of a node to the top of another one.
fn way(
    line: &Line,
    x: impl Fn(f32) -> Pixels,
    row: impl Fn(usize) -> Pixels,
    height: Pixels,
) -> Vec<Point<Pixels>> {
    let mut points = vec![];
    for (ix, at) in line.xs.windows(2).enumerate() {
        let from = point(x(at[0]), row(line.row + ix) + height);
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
