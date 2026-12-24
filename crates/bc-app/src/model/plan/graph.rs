//! Where each stage of a plan goes in its drawing. The stages that can run at
//! the same time share a row, and what depends on them is further down.

use bc_domain::plan::waves;
use bc_proto::{Plan, PlanSpec, StageId};

/// How wide things are, for a stage of width 1.
const GAP: f32 = 0.1;
/// The room for a line that crosses a row.
const PASS: f32 = 0.08;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Stage(StageId),
    /// Where all of them come together.
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub node: Node,
    pub row: usize,
    /// Its middle, in widths of a stage.
    pub x: f32,
}

/// The way from what has to be done first, with its place in each row.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub from: Node,
    pub to: Node,
    /// The first one is the one of `from`, and there is one for each row until
    /// the one of `to`.
    pub xs: Vec<f32>,
    pub row: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub nodes: Vec<Placed>,
    pub lines: Vec<Line>,
    pub rows: usize,
    /// In widths of a stage.
    pub width: f32,
}

impl Graph {
    pub fn place(&self, node: &Node) -> Option<&Placed> {
        self.nodes.iter().find(|placed| placed.node == *node)
    }

    /// The one that the arrows of the keyboard go to.
    pub fn next(&self, from: &Node, right: isize, down: isize) -> Option<&Node> {
        let from = self.place(from)?;
        let row = from.row.checked_add_signed(down)?;
        let others = self.nodes.iter().filter(|other| other.row == row && other.node != from.node);
        let ahead = others.filter(|other| right == 0 || (other.x > from.x) == (right > 0));
        ahead.min_by(|a, b| (a.x - from.x).abs().total_cmp(&(b.x - from.x).abs())).map(|placed| &placed.node)
    }
}

/// Something in a row: a node, or a line on its way further down.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Node(usize),
    Pass(usize),
}

pub fn graph(plan: &Plan) -> Graph {
    let has_end = !plan.finish.is_empty();
    let mut rows = waves(&plan.spec).unwrap_or_else(|_| {
        // It was checked, so there are no cycles; in case there are, a list.
        plan.spec.stages.iter().map(|stage| vec![stage.id.clone()]).collect()
    });
    rows.retain(|row| !row.is_empty());
    let mut nodes: Vec<(Node, usize)> = vec![];
    for (row, wave) in rows.iter().enumerate() {
        nodes.extend(wave.iter().map(|id| (Node::Stage(id.clone()), row)));
    }
    let mut lines = needs(&plan.spec);
    let count = rows.len() + usize::from(has_end);
    if has_end {
        let is_last = |id: &StageId| !plan.spec.stages.iter().any(|stage| stage.depends_on.contains(id));
        let last = plan.spec.stages.iter().map(|stage| &stage.id).filter(|id| is_last(id));
        lines.extend(last.map(|id| (Node::Stage(id.clone()), Node::End)));
        nodes.push((Node::End, count - 1));
    }
    let find = |node: &Node| nodes.iter().position(|(other, _)| other == node);
    let lines: Vec<(usize, usize)> =
        lines.iter().filter_map(|(from, to)| Some((find(from)?, find(to)?))).collect();

    let mut items: Vec<Vec<Item>> = vec![vec![]; count];
    for (ix, (_, row)) in nodes.iter().enumerate() {
        items[*row].push(Item::Node(ix));
    }
    for (ix, (from, to)) in lines.iter().enumerate() {
        for row in &mut items[nodes[*from].1 + 1..nodes[*to].1] {
            row.push(Item::Pass(ix));
        }
    }
    let xs = arrange(&mut items, &lines);

    let at = |item: Item, row: usize| {
        let ix = items[row].iter().position(|other| *other == item);
        ix.map_or(0., |ix| xs[row][ix])
    };
    let width = items.iter().map(|row| width_of(row)).fold(0., f32::max);
    Graph {
        lines: lines
            .iter()
            .enumerate()
            .map(|(ix, (from, to))| {
                let (first, last) = (nodes[*from].1, nodes[*to].1);
                let xs = (first..=last).map(|row| match row {
                    row if row == first => at(Item::Node(*from), row),
                    row if row == last => at(Item::Node(*to), row),
                    row => at(Item::Pass(ix), row),
                });
                Line { from: nodes[*from].0.clone(), to: nodes[*to].0.clone(), xs: xs.collect(), row: first }
            })
            .collect(),
        nodes: nodes
            .iter()
            .enumerate()
            .map(|(ix, (node, row))| Placed { node: node.clone(), row: *row, x: at(Item::Node(ix), *row) })
            .collect(),
        rows: count,
        width,
    }
}

/// What goes before each stage, without what others that go before it already
/// wait for.
fn needs(spec: &PlanSpec) -> Vec<(Node, Node)> {
    let mut lines = vec![];
    for stage in &spec.stages {
        let implied = |id: &StageId| {
            let mut others = stage.depends_on.iter().filter(|other| *other != id);
            others.any(|other| bc_domain::plan::ancestors(spec, other).contains(id))
        };
        let direct = stage.depends_on.iter().filter(|id| !implied(id));
        lines.extend(direct.map(|id| (Node::Stage(id.clone()), Node::Stage(stage.id.clone()))));
    }
    lines
}

fn width(item: Item) -> f32 {
    match item {
        Item::Node(_) => 1.,
        Item::Pass(_) => PASS,
    }
}

fn width_of(row: &[Item]) -> f32 {
    row.iter().map(|item| width(*item)).sum::<f32>() + GAP * row.len().saturating_sub(1) as f32
}

/// Orders each row by what is above it, so that lines cross as little as
/// possible, and gives everything its place.
fn arrange(items: &mut [Vec<Item>], lines: &[(usize, usize)]) -> Vec<Vec<f32>> {
    let whole = items.iter().map(|row| width_of(row)).fold(0., f32::max);
    let mut xs: Vec<Vec<f32>> = vec![];
    for row in 0..items.len() {
        if row > 0 {
            let above = |item: Item| {
                let ix = items[row - 1].iter().position(|other| *other == item)?;
                Some(xs[row - 1][ix])
            };
            let of_line = |ix: usize| above(Item::Pass(ix)).or_else(|| above(Item::Node(lines[ix].0)));
            let middle = |item: &Item| match item {
                Item::Pass(ix) => of_line(*ix).unwrap_or(0.),
                Item::Node(node) => {
                    let into = lines.iter().enumerate().filter(|(_, (_, to))| to == node);
                    let from: Vec<_> = into.filter_map(|(ix, _)| of_line(ix)).collect();
                    from.iter().sum::<f32>() / from.len().max(1) as f32
                }
            };
            let mut order: Vec<_> = items[row].iter().map(|item| (middle(item), *item)).collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            items[row] = order.into_iter().map(|(_, item)| item).collect();
        }
        let mut x = (whole - width_of(&items[row])) / 2.;
        let place = |item: &Item| {
            let middle = x + width(*item) / 2.;
            x += width(*item) + GAP;
            middle
        };
        xs.push(items[row].iter().map(place).collect());
    }
    xs
}

#[cfg(test)]
mod tests {
    use bc_proto::PlanStatus;

    use super::super::tests::plan;
    use super::*;

    /// A plan with these stages: "c: a b" depends on a and b.
    fn draw(stages: &[&str]) -> Graph {
        let mut plan = plan("m", PlanStatus::Draft);
        let template = plan.spec.stages[0].clone();
        plan.spec.stages = stages
            .iter()
            .map(|text| {
                let (id, after) = text.split_once(':').unwrap_or((text, ""));
                let depends_on = after.split_whitespace().map(Into::into).collect();
                bc_proto::StageSpec { id: id.into(), depends_on, ..template.clone() }
            })
            .collect();
        graph(&plan)
    }

    /// The nodes of each row, from left to right.
    fn rows(graph: &Graph) -> Vec<String> {
        let row = |row: usize| {
            let mut nodes: Vec<_> = graph.nodes.iter().filter(|node| node.row == row).collect();
            nodes.sort_by(|a, b| a.x.total_cmp(&b.x));
            let name = |placed: &&Placed| match &placed.node {
                Node::Stage(id) => id.clone(),
                Node::End => "end".into(),
            };
            nodes.iter().map(name).collect::<Vec<_>>().join(" ")
        };
        (0..graph.rows).map(row).collect()
    }

    fn lines(graph: &Graph) -> Vec<String> {
        let name = |node: &Node| match node {
            Node::Stage(id) => id.clone(),
            Node::End => "end".into(),
        };
        graph.lines.iter().map(|line| format!("{}-{}", name(&line.from), name(&line.to))).collect()
    }

    #[test]
    fn what_runs_together_shares_a_row() {
        let graph = draw(&["a", "b", "c: a", "d: a b", "e: c d"]);
        assert_eq!(rows(&graph), ["a b", "c d", "e", "end"]);
        assert_eq!(lines(&graph), ["a-c", "a-d", "b-d", "c-e", "d-e", "e-end"]);
    }

    #[test]
    fn a_line_that_others_already_say_is_not_drawn() {
        assert_eq!(lines(&draw(&["a", "b: a", "c: a b"])), ["a-b", "b-c", "c-end"]);
    }

    #[test]
    fn a_row_follows_the_order_of_what_is_above() {
        let graph = draw(&["a", "b", "x: b", "y: a"]);
        assert_eq!(rows(&graph), ["a b", "y x", "end"]);
    }

    #[test]
    fn a_long_line_has_its_own_place_in_the_rows_that_it_crosses() {
        let graph = draw(&["a", "b", "c: b", "d: a c"]);
        let line = graph.lines.iter().find(|line| line.xs.len() == 3).unwrap();
        let c = graph.place(&Node::Stage("c".into())).unwrap().x;
        assert!((line.xs[1] - c).abs() >= 0.5, "it goes beside c, not under it");
        assert!(graph.nodes.iter().all(|node| node.x >= 0.5 && node.x + 0.5 <= graph.width + 0.001));
    }

    #[test]
    fn the_arrows_go_to_the_nearest_one() {
        let graph = draw(&["a", "b", "c: a b"]);
        let node = |id: &str| Node::Stage(id.into());
        assert_eq!(graph.next(&node("a"), 1, 0), Some(&node("b")));
        assert_eq!(graph.next(&node("b"), 1, 0), None);
        assert_eq!(graph.next(&node("a"), 0, 1), Some(&node("c")));
        assert_eq!(graph.next(&node("c"), 0, 1), Some(&Node::End));
        assert_eq!(graph.next(&node("a"), 0, -1), None);
    }
}
