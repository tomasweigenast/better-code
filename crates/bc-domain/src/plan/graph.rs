//! What goes before what.

use anyhow::{Result, bail};
use bc_proto::{PlanSpec, StageId, StageSpec};

/// The stages that can run at the same time: each wave only depends on the
/// ones before it.
pub fn waves(spec: &PlanSpec) -> Result<Vec<Vec<StageId>>> {
    let mut waves: Vec<Vec<StageId>> = vec![];
    let mut left: Vec<&StageSpec> = spec.stages.iter().collect();
    while !left.is_empty() {
        let waits = |stage: &StageSpec| stage.depends_on.iter().any(|id| left.iter().any(|s| s.id == *id));
        let (later, now): (Vec<_>, Vec<_>) = left.iter().copied().partition(|stage| waits(stage));
        if now.is_empty() {
            bail!("dependency cycle: {}", cycle(&later).join(" → "));
        }
        waves.push(now.iter().map(|stage| stage.id.clone()).collect());
        left = later;
    }
    Ok(waves)
}

/// One among stages that all wait for another of them.
fn cycle<'a>(stages: &[&'a StageSpec]) -> Vec<&'a str> {
    let mut path: Vec<&str> = vec![];
    let mut next = stages.first().copied();
    while let Some(stage) = next {
        if let Some(start) = path.iter().position(|id| *id == stage.id) {
            path.push(&stage.id);
            return path.split_off(start);
        }
        path.push(&stage.id);
        next = stages.iter().copied().find(|other| stage.depends_on.contains(&other.id));
    }
    path
}

/// The ones that the plan puts first, and then the others, by wave.
pub fn merge_order(spec: &PlanSpec) -> Vec<StageId> {
    let mut order: Vec<StageId> = vec![];
    // Without cycles: the plan was checked.
    let waves = waves(spec).unwrap_or_default();
    for id in spec.merge.order.iter().chain(waves.iter().flatten()) {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    order
}

/// All the stages it depends on, also through others, in plan order.
pub fn ancestors(spec: &PlanSpec, stage: &str) -> Vec<StageId> {
    let mut found: Vec<&str> = vec![];
    let mut left = vec![stage];
    while let Some(stage) = left.pop().and_then(|id| spec.stage(id)) {
        for id in &stage.depends_on {
            if !found.contains(&id.as_str()) {
                found.push(id);
                left.push(id);
            }
        }
    }
    let stages = spec.stages.iter().map(|stage| &stage.id);
    stages.filter(|id| found.contains(&id.as_str())).cloned().collect()
}

/// The ones that depend on it, also through others.
pub(super) fn dependents(spec: &PlanSpec, stage: &str) -> Vec<StageId> {
    let stages = spec.stages.iter().map(|stage| &stage.id);
    stages.filter(|id| ancestors(spec, id).iter().any(|a| a == stage)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::super::testing::spec;
    use super::*;

    const PLAN: &str = "name: x\nstages:\n- {id: a, prompt: p}\n- {id: d, prompt: p, depends_on: [c, b]}\n\
                        - {id: b, prompt: p, depends_on: [a]}\n- {id: c, prompt: p, depends_on: [a]}\n\
                        - {id: e, prompt: p}\n";

    #[test]
    fn waves_go_by_depth() {
        assert_eq!(waves(&spec(PLAN)).unwrap(), [vec!["a", "e"], vec!["b", "c"], vec!["d"]]);
    }

    #[test]
    fn a_cycle_says_its_stages() {
        let mut spec = spec(PLAN);
        spec.stages[2].depends_on = vec!["a".into(), "d".into()];
        let error = waves(&spec).unwrap_err().to_string();
        assert_eq!(error, "dependency cycle: d → b → d");
    }

    #[test]
    fn the_merge_starts_with_the_ones_that_the_plan_says() {
        let mut spec = spec(PLAN);
        assert_eq!(merge_order(&spec), ["a", "e", "b", "c", "d"]);
        spec.merge.order = vec!["e".into(), "c".into()];
        assert_eq!(merge_order(&spec), ["e", "c", "a", "b", "d"]);
    }

    #[test]
    fn what_a_stage_depends_on_and_what_depends_on_it() {
        let spec = spec(PLAN);
        assert_eq!(ancestors(&spec, "d"), ["a", "b", "c"]);
        assert_eq!(ancestors(&spec, "a"), [""; 0]);
        assert_eq!(ancestors(&spec, "z"), [""; 0]);
        assert_eq!(dependents(&spec, "a"), ["d", "b", "c"]);
        assert_eq!(dependents(&spec, "e"), [""; 0]);
    }
}
