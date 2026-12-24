//! What the work used and cost: rows that add up, the sums of them, and the
//! report of a question about them.
//!
//! Rows of a session's telemetry, its status line and the recall of memories
//! are added up while they are about the same work on the same day. A run of
//! an agent is one row each: when it ends, in the same transaction that ends it.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use bc_proto::{
    Agent, AgentId, CheckCounts, Millis, PlanId, ProjectId, SessionId, Tokens, Usage, UsageBy, UsageFilter,
    Usd,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::Store;
use crate::agents::save_agent_in;

/// Who told what was used. The same words as the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A session, by OpenTelemetry.
    Otel,
    /// A session, by its status line: only the cost.
    Status,
    /// An agent, when it ended.
    Result,
    /// A model that chose memories.
    Recall,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Otel => "otel",
            Self::Status => "status",
            Self::Result => "result",
            Self::Recall => "recall",
        }
    }

    /// Whether rows of it are added up, rather than one per run.
    fn accumulates(self) -> bool {
        self != Self::Result
    }
}

/// What is about to be added to the usage.
#[derive(Clone, Debug, PartialEq)]
pub struct NewUsage {
    pub source: Source,
    pub project: ProjectId,
    pub session: Option<SessionId>,
    /// The process of the session.
    pub run: Option<i64>,
    pub agent: Option<AgentId>,
    pub plan: Option<PlanId>,
    pub stage: Option<String>,
    pub task: Option<i64>,
    pub role: Option<String>,
    pub backend: String,
    pub model: Option<String>,
    pub at: Millis,
    /// Of better-code.
    pub version: String,
    /// Its `unknown` is not stored: it is counted from the rows.
    pub usage: Usage,
}

const SESSION_SOURCES: &str = "('otel', 'status')";

/// The sums of the columns of usage that [`sums`] reads, in this order.
const SUMS: &str =
    "SUM(cost), COUNT(cost), SUM(CASE WHEN source = 'result' AND cost IS NULL THEN 1 ELSE 0 END),
    COUNT(input) + COUNT(output) + COUNT(cache_read) + COUNT(cache_write),
    SUM(input), SUM(output), SUM(cache_read), SUM(cache_write)";

impl Store {
    /// Adds what was used. Accumulating rows of the same work and day are added up.
    pub fn add_usage(&self, row: &NewUsage) -> Result<()> {
        self.write(|db| add(db, row))
    }

    /// What a session's telemetry says. Its status line rows of the same run
    /// are the same cost, so they go, but only when telemetry says a cost: tokens
    /// alone never erase a known one. Returns the cost that went away.
    pub fn add_telemetry(&self, row: &NewUsage) -> Result<Usd> {
        self.write(|db| {
            add(db, row)?;
            let (Some(session), Some(run), Some(_)) = (&row.session, row.run, row.usage.cost) else {
                return Ok(Usd::default());
            };
            let removed: Option<i64> = db.query_row(
                "SELECT SUM(cost) FROM usage WHERE source = 'status' AND session = ?1 AND run = ?2",
                params![session, run],
                |r| r.get(0),
            )?;
            db.execute(
                "DELETE FROM usage WHERE source = 'status' AND session = ?1 AND run = ?2",
                params![session, run],
            )?;
            Ok(Usd(removed.unwrap_or_default()))
        })
    }

    /// The total cost in a status line, which is the total of its process.
    /// Adds what it is over the last one, and returns that. Nothing is added
    /// when telemetry of the same run already says the cost.
    pub fn add_status_cost(&self, row: &NewUsage, total: Usd) -> Result<Usd> {
        self.write(|db| {
            let session = row.session.as_deref().context("a status line without a session")?;
            let seen: Option<i64> = db
                .query_row("SELECT cost_seen FROM sessions WHERE id = ?1", [session], |r| r.get(0))
                .optional()?
                .with_context(|| format!("there is no session {session}"))?;
            // Lower than before: the process started again from zero.
            let delta = match seen {
                Some(seen) if total.0 >= seen => Usd(total.0 - seen),
                _ => total,
            };
            db.execute("UPDATE sessions SET cost_seen = ?2 WHERE id = ?1", params![session, total.0])?;
            let told: bool = db.query_row(
                "SELECT EXISTS (SELECT 1 FROM usage WHERE source = 'otel' AND session = ?1 AND run IS ?2 AND cost IS NOT NULL)",
                params![session, row.run],
                |r| r.get(0),
            )?;
            if told || delta == Usd(0) {
                return Ok(Usd(0));
            }
            let usage = Usage { cost: Some(delta), tokens: None, unknown: 0 };
            add(db, &NewUsage { usage, ..row.clone() })?;
            Ok(delta)
        })
    }

    /// Every row of a report, grouped by `by`, with the filter. The key is the
    /// day, or the id of what it is; `None` for what is gone or was never there.
    /// Days come newest first, the others by cost.
    pub fn usage_report(&self, filter: &UsageFilter, by: UsageBy) -> Result<Vec<(Option<String>, Usage)>> {
        let key = match by {
            UsageBy::Day => "strftime('%Y-%m-%d', at / 1000, 'unixepoch', 'localtime')",
            UsageBy::Project => "CAST(project AS TEXT)",
            UsageBy::Plan => "plan",
            UsageBy::Stage => {
                "CASE WHEN plan IS NOT NULL AND stage IS NOT NULL THEN plan || '/' || stage END"
            }
            UsageBy::Task => "CAST(task AS TEXT)",
            UsageBy::Session => "session",
            UsageBy::Agent => "agent",
            UsageBy::Role => "role",
            UsageBy::Model => "model",
            UsageBy::Version => "version",
        };
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {key} AS key, {SUMS} FROM usage
             WHERE (?1 IS NULL OR project = ?1) AND (?2 IS NULL OR plan = ?2)
               AND (?3 IS NULL OR at >= ?3) AND (?4 IS NULL OR at < ?4)
             GROUP BY 1"
        );
        let mut query = conn.prepare(&sql)?;
        let rows = query
            .query_map(params![filter.project, filter.plan, filter.since, filter.until], |r| {
                Ok((r.get::<_, Option<String>>(0)?, sums(r, 1)?))
            })?;
        let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        match by {
            UsageBy::Day => rows.sort_by(|a, b| b.0.cmp(&a.0)),
            _ => rows.sort_by(|a, b| b.1.cost.cmp(&a.1.cost).then_with(|| a.0.cmp(&b.0))),
        }
        Ok(rows)
    }

    /// What came out of the checks that ended, by role or by version. Nothing
    /// for the other questions. It is as old as the activity log.
    pub fn check_report(
        &self,
        filter: &UsageFilter,
        by: UsageBy,
    ) -> Result<HashMap<Option<String>, CheckCounts>> {
        let key = match by {
            UsageBy::Role => "role",
            UsageBy::Version => "version",
            _ => return Ok(HashMap::new()),
        };
        let conn = self.conn.lock();
        // The rounds of a task are those of its last check.
        let sql = format!(
            "WITH tasks AS (
                 SELECT data ->> '{key}' AS key, COUNT(*) AS runs, SUM(data ->> 'state' = 'failed') AS failed,
                     MAX(data ->> 'round') AS rounds, SUM(data ->> 'unread') AS unread,
                     SUM(data ->> 'denied') AS denied
                 FROM events
                 WHERE kind = 'flow.check'
                   AND (?1 IS NULL OR project = ?1) AND (?2 IS NULL OR data ->> 'plan' = ?2)
                   AND (?3 IS NULL OR at >= ?3) AND (?4 IS NULL OR at < ?4)
                 GROUP BY 1, project, COALESCE(data ->> 'task', session)
             )
             SELECT key, SUM(runs), SUM(failed), COUNT(*), SUM(rounds), SUM(unread), SUM(denied)
             FROM tasks GROUP BY key"
        );
        let mut query = conn.prepare(&sql)?;
        let rows =
            query.query_map(params![filter.project, filter.plan, filter.since, filter.until], |r| {
                let counts = CheckCounts {
                    runs: r.get(1)?,
                    failed: r.get(2)?,
                    tasks: r.get(3)?,
                    rounds: r.get(4)?,
                    unread: r.get(5)?,
                    denied: r.get(6)?,
                };
                Ok((r.get(0)?, counts))
            })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The end of a run of an agent: its row, and the agent as it is now, or
    /// neither. Both or none, so that a core that dies in between neither loses
    /// nor doubles what was used.
    pub fn end_agent(&self, agent: &Agent, answer: Option<&str>, run: &NewUsage) -> Result<()> {
        self.write(|db| {
            add(db, run)?;
            save_agent_in(db, agent, answer)
        })
    }

    /// What the telemetry of each session used, since it started, without its agents.
    pub fn session_usages(&self) -> Result<HashMap<SessionId, Usage>> {
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT session, {SUMS} FROM usage WHERE session IS NOT NULL AND source IN {SESSION_SOURCES} GROUP BY session"
        );
        let mut query = conn.prepare(&sql)?;
        let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, sums(r, 1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What each agent used in all the runs that ended.
    pub fn agent_usages(&self) -> Result<HashMap<AgentId, Usage>> {
        let conn = self.conn.lock();
        let sql = format!("SELECT agent, {SUMS} FROM usage WHERE agent IS NOT NULL GROUP BY agent");
        let mut query = conn.prepare(&sql)?;
        let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, sums(r, 1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A task that a session starts working on. Its usage is counted for it.
    pub fn add_task_run(&self, project: ProjectId, title: &str, at: Millis) -> Result<i64> {
        let conn = self.conn.lock();
        match conn.execute(
            "INSERT INTO task_runs (project, title, started_at) VALUES (?1, ?2, ?3)",
            params![project, title, at],
        ) {
            Ok(_) => Ok(conn.last_insert_rowid()),
            Err(e) if crate::removed(&e) => bail!("cannot start the task: its project was removed"),
            Err(e) => Err(e).context("cannot save the task run"),
        }
    }

    /// The titles of the task runs, by id.
    pub fn task_run_titles(&self) -> Result<HashMap<i64, String>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare("SELECT id, title FROM task_runs")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Adds the row, or adds it up with the one of the same work and day.
fn add(db: &Connection, row: &NewUsage) -> Result<()> {
    if row.source.accumulates() {
        let found = db
            .query_row(
                "SELECT id, cost, input, output, cache_read, cache_write FROM usage
                 WHERE source = ?1 AND project = ?2 AND session IS ?3 AND run IS ?4 AND model IS ?5
                   AND task IS ?6 AND stage IS ?7 AND plan IS ?8 AND version IS ?10
                   AND strftime('%Y-%m-%d', at / 1000, 'unixepoch', 'localtime')
                     = strftime('%Y-%m-%d', ?9 / 1000, 'unixepoch', 'localtime')
                 ORDER BY id LIMIT 1",
                params![
                    row.source.as_str(),
                    row.project,
                    row.session,
                    row.run,
                    row.model,
                    row.task,
                    row.stage,
                    row.plan,
                    row.at,
                    row.version
                ],
                |r| Ok((r.get::<_, i64>(0)?, read_usage(r, 1)?)),
            )
            .optional()?;
        if let Some((id, old)) = found {
            let usage = old + row.usage;
            let (cost, tokens) = columns(&usage);
            db.execute(
                "UPDATE usage SET cost = ?2, input = ?3, output = ?4, cache_read = ?5, cache_write = ?6 WHERE id = ?1",
                params![id, cost, tokens[0], tokens[1], tokens[2], tokens[3]],
            )?;
            return Ok(());
        }
    }
    let (cost, tokens) = columns(&row.usage);
    db.execute(
        "INSERT INTO usage (source, project, session, run, agent, plan, stage, task, role, backend, model, at,
             cost, input, output, cache_read, cache_write, version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            row.source.as_str(),
            row.project,
            row.session,
            row.run,
            row.agent,
            row.plan,
            row.stage,
            row.task,
            row.role,
            row.backend,
            row.model,
            row.at,
            cost,
            tokens[0],
            tokens[1],
            tokens[2],
            tokens[3],
            row.version
        ],
    )?;
    Ok(())
}

/// What the cost and the tokens are in their columns.
fn columns(usage: &Usage) -> (Option<i64>, [Option<i64>; 4]) {
    let tokens = usage.tokens.map_or([None; 4], |t| {
        [Some(t.input), Some(t.output), Some(t.cache_read), Some(t.cache_write)].map(|n| n.map(|n| n as i64))
    });
    (usage.cost.map(|cost| cost.0), tokens)
}

/// A row's usage from the columns that [`columns`] wrote, from `first` on.
fn read_usage(r: &Row, first: usize) -> rusqlite::Result<Usage> {
    let cost: Option<i64> = r.get(first)?;
    let tokens: [Option<i64>; 4] =
        [r.get(first + 1)?, r.get(first + 2)?, r.get(first + 3)?, r.get(first + 4)?];
    let tokens = tokens.iter().any(Option::is_some).then(|| {
        let n = |v: Option<i64>| v.unwrap_or_default() as u64;
        Tokens {
            input: n(tokens[0]),
            output: n(tokens[1]),
            cache_read: n(tokens[2]),
            cache_write: n(tokens[3]),
        }
    });
    Ok(Usage { cost: cost.map(Usd), tokens, unknown: 0 })
}

/// The usage of the sums in [`SUMS`], from `first` on.
fn sums(r: &Row, first: usize) -> rusqlite::Result<Usage> {
    let cost: Option<i64> = r.get(first)?;
    let costs: i64 = r.get(first + 1)?;
    let unknown: i64 = r.get(first + 2)?;
    let tokens: i64 = r.get(first + 3)?;
    let mut parts = [0_u64; 4];
    for (i, part) in parts.iter_mut().enumerate() {
        *part = r.get::<_, Option<i64>>(first + 4 + i)?.unwrap_or_default() as u64;
    }
    let [input, output, cache_read, cache_write] = parts;
    Ok(Usage {
        cost: (costs > 0).then(|| Usd(cost.unwrap_or_default())),
        tokens: (tokens > 0).then_some(Tokens { input, output, cache_read, cache_write }),
        unknown: unknown as u32,
    })
}

#[cfg(test)]
mod tests {
    use bc_proto::now;
    use serde_json::{Value, json};

    use super::*;
    use crate::FolderSpec;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("bc.db")).unwrap();
        store.create_project("p", &[FolderSpec { path: "/a".into(), alias: None, repo: None }]).unwrap();
        (dir, store)
    }

    fn recall(version: &str, cost: i64) -> NewUsage {
        NewUsage {
            source: Source::Recall,
            project: 1,
            session: None,
            run: None,
            agent: None,
            plan: None,
            stage: None,
            task: None,
            role: Some("memory".into()),
            backend: "claude".into(),
            model: None,
            at: now(),
            version: version.into(),
            usage: Usage { cost: Some(Usd(cost)), ..Usage::default() },
        }
    }

    #[test]
    fn versions_are_counted_apart() {
        let (_dir, s) = store();
        for (version, cost) in [("1.0.0", 1), ("1.1.0", 10), ("1.0.0", 2)] {
            s.add_usage(&recall(version, cost)).unwrap();
        }
        s.conn
            .lock()
            .execute("INSERT INTO usage (source, project, backend, at, cost) VALUES ('recall', 1, 'claude', 1, 100)", [])
            .unwrap();
        let rows = s.usage_report(&UsageFilter::default(), UsageBy::Version).unwrap();
        let rows: Vec<_> = rows.iter().map(|(key, usage)| (key.as_deref(), usage.cost.unwrap().0)).collect();
        assert_eq!(rows, [(None, 100), (Some("1.1.0"), 10), (Some("1.0.0"), 3)]);
    }

    #[test]
    fn checks_are_counted_by_role_and_by_version() {
        let (_dir, s) = store();
        let check = |role: &str, task: Value, session: &str, version: &str, state: &str, round: u32| {
            let data = json!({"role": role, "task": task, "version": version, "state": state, "round": round,
                "unread": 2, "denied": 1, "plan": null});
            s.add_event(Some(1), Some(session), "flow.check", &data).unwrap();
        };
        check("review", json!(7), "s", "1.0.0", "failed", 0);
        check("review", json!(7), "s", "1.0.0", "passed", 1);
        check("review", json!(8), "s", "1.1.0", "passed", 0);
        check("tests", json!(8), "s", "1.1.0", "error", 0);
        // Stages of a plan have no task: their flow is the session of the event.
        check("tests", Value::Null, "m9/api", "1.1.0", "passed", 0);
        s.add_event(Some(1), Some("s"), "flow.start", &json!({})).unwrap();

        let all = UsageFilter::default();
        let roles = s.check_report(&all, UsageBy::Role).unwrap();
        let counts = |runs, failed, tasks, rounds| CheckCounts {
            runs,
            failed,
            tasks,
            rounds,
            unread: runs * 2,
            denied: runs,
        };
        assert_eq!(roles[&Some("review".into())], counts(3, 1, 2, 1));
        assert_eq!(roles[&Some("tests".into())], counts(2, 0, 2, 0));
        let versions = s.check_report(&all, UsageBy::Version).unwrap();
        assert_eq!(versions[&Some("1.0.0".into())], counts(2, 1, 1, 1));
        assert_eq!(versions[&Some("1.1.0".into())], counts(3, 0, 2, 0));
        assert_eq!(versions[&Some("1.0.0".into())].rounds_per_task(), 1.);
        assert!(s.check_report(&all, UsageBy::Day).unwrap().is_empty());
        let other = UsageFilter { project: Some(2), ..all };
        assert!(s.check_report(&other, UsageBy::Role).unwrap().is_empty());
    }

    #[test]
    fn columns_keep_unknown_apart_from_zero() {
        let none = Usage::default();
        assert_eq!(columns(&none), (None, [None; 4]));
        let zero = Usage { cost: Some(Usd(0)), tokens: Some(Tokens::default()), unknown: 0 };
        assert_eq!(columns(&zero), (Some(0), [Some(0); 4]));
    }
}
