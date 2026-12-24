//! What the work cost, as text. Nobody reporting a cost is not the same as a
//! cost of nothing, so it is never written as `$0.00`.

use bc_proto::{Agent, CheckCounts, PlanRef, Session, Snapshot, Usage, UsageBy};

/// The cost, or `No data` when no run of the work said what it cost.
pub fn cost_text(usage: &Usage) -> String {
    match usage.cost {
        None => "No data".into(),
        Some(cost) => match usage.unknown {
            0 => cost.to_string(),
            n => format!("{cost} + {} without data", runs(n)),
        },
    }
}

/// The dollars alone, without the runs that said nothing: those are said beside it.
pub fn dollars_text(usage: &Usage) -> String {
    usage.cost.map_or_else(|| "No data".into(), |cost| cost.to_string())
}

/// Only the runs that said nothing: they are counted, not guessed.
pub fn unknown_text(usage: &Usage) -> Option<String> {
    (usage.unknown > 0 && usage.cost.is_some()).then(|| format!("+ {} without data", runs(usage.unknown)))
}

fn runs(n: u32) -> String {
    match n {
        1 => "1 run".into(),
        n => format!("{n} runs"),
    }
}

fn count(n: u32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// How the checks went: `5 checks · 2 failed · 0.7 rounds per task`, and what
/// they left without opening or were not allowed to do.
pub fn checks_text(checks: &CheckCounts) -> String {
    let mut parts = vec![
        count(checks.runs, "check", "checks"),
        format!("{} failed", checks.failed),
        format!("{:.1} rounds per task", checks.rounds_per_task()),
    ];
    if checks.unread > 0 {
        parts.push(format!("{} not opened", count(checks.unread, "file", "files")));
    }
    if checks.denied > 0 {
        parts.push(format!("{} denied", count(checks.denied, "command", "commands")));
    }
    parts.join(" · ")
}

/// `1.2M tokens`, `950 tokens`; nothing when nobody counted them.
pub fn tokens_text(usage: &Usage) -> Option<String> {
    usage.tokens.map(|tokens| format!("{} tokens", short(tokens.total())))
}

/// Tokens, shortened: `12.3k`, `4.5M`.
pub fn short(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// The total of the work in one line: cost, then tokens.
pub fn line(usage: &Usage) -> String {
    let mut parts = vec![cost_text(usage)];
    parts.extend(tokens_text(usage));
    parts.join(" · ")
}

/// What the sessions and agents that a plan asked for have used, in all.
pub fn of_plan(snapshot: &Snapshot, plan: &str) -> Usage {
    of_work(snapshot, |work| work.plan.as_ref().is_some_and(|r| r.plan == plan))
}

/// What the work of one stage of a plan has used.
pub fn of_stage(snapshot: &Snapshot, plan: &str, stage: &str) -> Usage {
    of_work(snapshot, |work| {
        work.plan.as_ref().is_some_and(|r| r.plan == plan && r.stage.as_deref() == Some(stage))
    })
}

/// Sessions and agents count apart: a session's usage leaves out its agents.
fn of_work(snapshot: &Snapshot, takes: impl Fn(Work<'_>) -> bool) -> Usage {
    let sessions = snapshot.sessions.iter().filter(|s| takes(Work::session(s))).map(|s| s.usage);
    let agents = snapshot.agents.iter().filter(|a| takes(Work::agent(a))).map(|a| a.usage);
    sessions.chain(agents).fold(Usage::default(), |total, usage| total + usage)
}

/// Either a session or an agent, for the sums above.
#[derive(Clone, Copy)]
struct Work<'a> {
    plan: Option<&'a PlanRef>,
}

impl<'a> Work<'a> {
    fn session(session: &'a Session) -> Self {
        Self { plan: session.plan.as_ref() }
    }

    fn agent(agent: &'a Agent) -> Self {
        Self { plan: agent.plan.as_ref() }
    }
}

/// What a breakdown is called in the header of its column.
pub fn by_name(by: UsageBy) -> &'static str {
    match by {
        UsageBy::Day => "Day",
        UsageBy::Project => "Project",
        UsageBy::Plan => "Plan",
        UsageBy::Stage => "Stage",
        UsageBy::Task => "Task",
        UsageBy::Session => "Session",
        UsageBy::Agent => "Agent",
        UsageBy::Role => "Agent role",
        UsageBy::Model => "Model",
        UsageBy::Version => "Version",
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::{Tokens, Usd};

    use super::*;

    #[test]
    fn nobody_reporting_is_no_data_not_zero() {
        assert_eq!(cost_text(&Usage::default()), "No data");
        assert_eq!(cost_text(&Usage { cost: Some(Usd(0)), ..Usage::default() }), "$0.00");
    }

    #[test]
    fn runs_without_data_are_counted_next_to_the_total() {
        let usage = Usage { cost: Some(Usd(1_230_000_000)), tokens: None, unknown: 2 };
        assert_eq!(cost_text(&usage), "$1.23 + 2 runs without data");
        assert_eq!(unknown_text(&usage).as_deref(), Some("+ 2 runs without data"));
        // Without a cost there is nothing to add them to.
        assert_eq!(cost_text(&Usage { unknown: 1, ..Usage::default() }), "No data");
        assert_eq!(unknown_text(&Usage { unknown: 1, ..Usage::default() }), None);
    }

    #[test]
    fn checks_say_only_what_happened() {
        let checks = CheckCounts { runs: 5, failed: 2, tasks: 3, rounds: 2, unread: 1, denied: 4 };
        let all = "5 checks · 2 failed · 0.7 rounds per task · 1 file not opened · 4 commands denied";
        assert_eq!(checks_text(&checks), all);
        let clean = CheckCounts { runs: 1, tasks: 1, ..CheckCounts::default() };
        assert_eq!(checks_text(&clean), "1 check · 0 failed · 0.0 rounds per task");
    }

    #[test]
    fn tokens_are_shortened() {
        assert_eq!(short(950), "950");
        assert_eq!(short(12_345), "12.3k");
        assert_eq!(short(1_250_000), "1.2M");
    }

    #[test]
    fn the_line_has_cost_then_tokens() {
        let usage = Usage {
            cost: Some(Usd(2_000_000_000)),
            tokens: Some(Tokens { input: 1_000, output: 500, cache_read: 0, cache_write: 0 }),
            unknown: 0,
        };
        assert_eq!(line(&usage), "$2.00 · 1.5k tokens");
        assert_eq!(line(&Usage::default()), "No data");
    }

    #[test]
    fn a_plan_with_no_reported_work_is_no_data_not_zero() {
        let snapshot = Snapshot::default();
        assert_eq!(line(&of_plan(&snapshot, "shop")), "No data");
        assert_eq!(line(&of_stage(&snapshot, "shop", "build")), "No data");
    }

    fn spent(dollars: f64) -> Usage {
        Usage { cost: Usd::from_dollars(dollars), ..Usage::default() }
    }

    #[test]
    fn a_plan_adds_its_sessions_and_agents_and_a_stage_only_its_own() {
        use crate::model::tests::{agent, session};
        use bc_proto::{AgentStatus, PlanRef, Snapshot};
        let mut snapshot = Snapshot::default();
        let mut build = session("s1", 1, Default::default());
        build.usage = spent(2.0);
        build.plan = Some(PlanRef::stage("shop", "build"));
        let mut review = session("s2", 1, Default::default());
        review.usage = spent(1.0);
        review.plan = Some(PlanRef::stage("shop", "review"));
        let mut helper = agent("a1", Some("s1"), AgentStatus::Running);
        helper.usage = spent(0.5);
        helper.plan = Some(PlanRef::stage("shop", "build"));
        snapshot.sessions = vec![build, review];
        snapshot.agents = vec![helper];
        assert_eq!(line(&of_plan(&snapshot, "shop")), "$3.50");
        assert_eq!(line(&of_stage(&snapshot, "shop", "build")), "$2.50");
        assert_eq!(line(&of_plan(&snapshot, "other")), "No data");
    }
}
