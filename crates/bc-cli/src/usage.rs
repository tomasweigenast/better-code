//! `bcode usage`: what the work cost.

use anyhow::{Result, bail};
use bc_client::Client;
use bc_proto::{CheckCounts, Reply, Request, Tokens, Usage, UsageBy, UsageFilter, now};

use crate::args::{self, By};
use crate::output::{Cell, Style, print, print_json, print_table};
use crate::projects::{find, snapshot};

pub fn run(args: args::Usage) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let project = match args.project {
        Some(project) => Some(find(&snapshot(&mut client)?.projects, &project)?.id),
        None => None,
    };
    let since = args.since.map(|time| now() - time.as_millis() as i64);
    let filter = UsageFilter { project, plan: args.plan, since, until: None };
    let Reply::Usage(report) = client.request(&Request::Usage { filter, by: by(args.by) })? else {
        bail!("unexpected reply")
    };
    if args.json {
        return print_json(&report);
    }
    if report.rows.is_empty() {
        return print("nothing was used\n");
    }
    let row = |label: &str, usage: &Usage, style| {
        let [input, output, cache] = tokens(usage.tokens);
        let missing = match usage.unknown {
            0 => String::new(),
            1 => "1 run without data".into(),
            n => format!("{n} runs without data"),
        };
        [
            Cell::new(label, style),
            Cell::new(cost(usage), style),
            input.into(),
            output.into(),
            cache.into(),
            Cell::new(missing, Style::Dim),
        ]
    };
    let mut rows: Vec<_> = report.rows.iter().map(|r| row(&r.label, &r.usage, Style::Plain)).collect();
    rows.push(row("total", &report.total, Style::Active));
    let head = args.by.name();
    print_table([&head, "COST (EST.)", "INPUT", "OUTPUT", "CACHE", ""], rows)?;

    let checks: Vec<_> = report.rows.iter().filter_map(|r| Some(check_row(&r.label, r.checks?))).collect();
    if checks.is_empty() {
        return Ok(());
    }
    print("\n")?;
    print_table([&head, "CHECKS", "FAILED", "ROUNDS/TASK", "UNREAD FILES", "DENIED COMMANDS"], checks)
}

/// How the checks of a role or a version went.
fn check_row(label: &str, checks: CheckCounts) -> [Cell; 6] {
    let CheckCounts { runs, failed, unread, denied, .. } = checks;
    let rounds = format!("{:.1}", checks.rounds_per_task());
    [
        label.into(),
        runs.to_string().into(),
        failed.to_string().into(),
        rounds.into(),
        unread.to_string().into(),
        denied.to_string().into(),
    ]
}

/// Nobody said it: that is not the same as nothing.
pub fn cost(usage: &Usage) -> String {
    usage.cost.map_or_else(|| "no data".into(), |cost| cost.to_string())
}

fn tokens(tokens: Option<Tokens>) -> [String; 3] {
    match tokens {
        None => Default::default(),
        Some(t) => [t.input, t.output, t.cache_read + t.cache_write].map(short),
    }
}

fn short(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..1_000_000 => format!("{:.1}k", count as f64 / 1e3),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

impl By {
    fn name(self) -> String {
        clap::ValueEnum::to_possible_value(&self).map(|v| v.get_name().to_uppercase()).unwrap_or_default()
    }
}

fn by(by: By) -> UsageBy {
    match by {
        By::Day => UsageBy::Day,
        By::Project => UsageBy::Project,
        By::Plan => UsageBy::Plan,
        By::Stage => UsageBy::Stage,
        By::Task => UsageBy::Task,
        By::Session => UsageBy::Session,
        By::Agent => UsageBy::Agent,
        By::Role => UsageBy::Role,
        By::Model => UsageBy::Model,
        By::Version => UsageBy::Version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_short() {
        assert_eq!([999, 1000, 12_345, 2_500_000].map(short), ["999", "1.0k", "12.3k", "2.5M"]);
    }
}
