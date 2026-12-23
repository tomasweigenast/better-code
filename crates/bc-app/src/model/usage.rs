//! What the work cost, as text. Nobody reporting a cost is not the same as a
//! cost of nothing, so it is never written as `$0.00`.

use bc_proto::{Usage, UsageBy};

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
}
