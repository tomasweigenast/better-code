//! The checks of a project, as they are edited.

use bc_proto::{AgentChoice, ProjectConfig, Step, StepKind};

/// Groups that run one after the other, each with steps that run together.
pub type Checks = Vec<Vec<Step>>;

/// The place of a step: its group, and where it is in it.
pub fn find(checks: &Checks, name: &str) -> Option<(usize, usize)> {
    let place = |(group, steps): (usize, &Vec<Step>)| {
        steps.iter().position(|step| step.name == name).map(|ix| (group, ix))
    };
    checks.iter().enumerate().find_map(place)
}

fn take(checks: &mut Checks, name: &str) -> Option<(usize, Step)> {
    let (group, ix) = find(checks, name)?;
    Some((group, checks[group].remove(ix)))
}

/// Runs a step before the ones that run with it or, if it is alone, before
/// the group above.
pub fn earlier(checks: &mut Checks, name: &str) {
    let Some((group, step)) = take(checks, name) else { return };
    if checks[group].is_empty() {
        checks.remove(group);
        checks.insert(group.saturating_sub(1), vec![step]);
    } else {
        checks.insert(group, vec![step]);
    }
}

/// The other way around.
pub fn later(checks: &mut Checks, name: &str) {
    let Some((group, step)) = take(checks, name) else { return };
    if checks[group].is_empty() {
        checks.remove(group);
    }
    checks.insert((group + 1).min(checks.len()), vec![step]);
}

/// Runs a step at the same time as the group above.
pub fn join(checks: &mut Checks, name: &str) {
    if find(checks, name).is_none_or(|(group, _)| group == 0) {
        return;
    }
    let Some((group, step)) = take(checks, name) else { return };
    checks[group - 1].push(step);
    checks.retain(|steps| !steps.is_empty());
}

pub fn remove(checks: &mut Checks, name: &str) {
    take(checks, name);
    checks.retain(|steps| !steps.is_empty());
}

/// Changes a step, or adds it at the end if there is none with that name.
pub fn set(checks: &mut Checks, name: Option<&str>, step: Step) {
    match name.and_then(|name| find(checks, name)) {
        Some((group, ix)) => checks[group][ix] = step,
        None => checks.push(vec![step]),
    }
}

/// A name that no step has yet, e.g. "review 2".
pub fn free_name(checks: &Checks, kind: StepKind) -> String {
    let base = match kind {
        StepKind::Custom => "check".into(),
        kind => Step::new(kind).name,
    };
    let numbered = (2..).map(|n| format!("{base} {n}"));
    let mut names = std::iter::once(base.clone()).chain(numbered);
    names.find(|name| find(checks, name).is_none()).unwrap_or(base)
}

pub fn kind(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Review => "Reads the changes and looks for problems",
        StepKind::Tests => "Writes the tests that are missing and runs them",
        StepKind::Custom => "Does what you tell it",
    }
}

/// Who does it, e.g. "codex · gpt-5 · high".
pub fn choice(choice: &AgentChoice) -> String {
    let parts =
        [choice.backend.as_deref().or(Some("claude")), choice.model.as_deref(), choice.effort.as_deref()];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The way of a change in a project, in a line.
pub fn summary(config: &ProjectConfig) -> String {
    let names = |steps: &Vec<Step>| steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" + ");
    let checks: Vec<_> = config.checks.iter().map(names).collect();
    let approval = if config.auto_approve { "your approval if something is found" } else { "your approval" };
    let steps = checks.iter().map(String::as_str).chain([approval]);
    steps.chain(config.commit.then_some("commit")).collect::<Vec<_>>().join(" → ")
}

/// What the limits of a project can be, with the one that it has.
pub fn with_current(usual: &[usize], current: Option<usize>) -> Vec<usize> {
    let mut all: Vec<_> = usual.iter().copied().chain(current).collect();
    all.sort_unstable();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From "a b, c": `a` and `b` together, and then `c`.
    fn checks(text: &str) -> Checks {
        let step = |name: &str| Step { name: name.into(), ..Step::new(StepKind::Review) };
        let group = |names: &str| names.split_whitespace().map(step).collect();
        text.split(", ").map(group).collect()
    }

    fn after(text: &str, change: impl Fn(&mut Checks)) -> String {
        let mut all = checks(text);
        change(&mut all);
        let names = |steps: &Vec<Step>| steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(" ");
        all.iter().map(names).collect::<Vec<_>>().join(", ")
    }

    #[test]
    fn a_step_moves_with_its_group_or_out_of_it() {
        assert_eq!(after("a, b, c", |all| earlier(all, "c")), "a, c, b");
        assert_eq!(after("a, b, c", |all| earlier(all, "a")), "a, b, c");
        assert_eq!(after("a, b c", |all| earlier(all, "c")), "a, c, b");
        assert_eq!(after("a, b, c", |all| later(all, "a")), "b, a, c");
        assert_eq!(after("a, b, c", |all| later(all, "c")), "a, b, c");
        assert_eq!(after("a b, c", |all| later(all, "a")), "b, a, c");
        assert_eq!(after("a", |all| later(all, "gone")), "a");
    }

    #[test]
    fn steps_run_together_or_apart() {
        assert_eq!(after("a, b, c", |all| join(all, "b")), "a b, c");
        assert_eq!(after("a, b c", |all| join(all, "b")), "a b, c");
        assert_eq!(after("a, b", |all| join(all, "a")), "a, b");
        assert_eq!(after("a, b, c", |all| remove(all, "b")), "a, c");
        assert_eq!(after("a b", |all| remove(all, "b")), "a");
    }

    #[test]
    fn a_step_is_changed_where_it_is_or_added_at_the_end() {
        let named = |name: &str| Step { name: name.into(), ..Step::new(StepKind::Tests) };
        assert_eq!(after("a b, c", |all| set(all, Some("b"), named("x"))), "a x, c");
        assert_eq!(after("a, c", |all| set(all, None, named("x"))), "a, c, x");
    }

    #[test]
    fn names_are_not_repeated() {
        assert_eq!(free_name(&checks("a"), StepKind::Review), "review");
        assert_eq!(free_name(&checks("review"), StepKind::Review), "review 2");
        assert_eq!(free_name(&checks("check"), StepKind::Custom), "check 2");
    }

    #[test]
    fn the_way_of_a_change_in_a_line() {
        let mut config = ProjectConfig::default();
        assert_eq!(summary(&config), "review → tests → your approval → commit");
        config.checks = checks("a b");
        (config.auto_approve, config.commit) = (true, false);
        assert_eq!(summary(&config), "a + b → your approval if something is found");
    }

    #[test]
    fn who_does_a_check() {
        assert_eq!(choice(&AgentChoice::default()), "claude");
        let codex = AgentChoice { backend: Some("codex".into()), model: None, effort: Some("high".into()) };
        assert_eq!(choice(&codex), "codex · high");
    }

    #[test]
    fn an_unusual_limit_can_be_seen() {
        assert_eq!(with_current(&[1, 5], Some(3)), [1, 3, 5]);
        assert_eq!(with_current(&[1, 5], Some(5)), [1, 5]);
        assert_eq!(with_current(&[1, 5], None), [1, 5]);
    }
}
