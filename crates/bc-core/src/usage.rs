//! What the work costs. Each source says what it used, and this writes it down
//! with what it was about: the project, the session, the agent, the plan and
//! its stage, the task and the role. See the comment on `usage` in the schema.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::Result;
use bc_domain::otel::{Sample, Signal, TokenKind};
use bc_proto::{
    Agent, Change, Project, ProjectId, Session, SessionId, Snapshot, Tokens, Usage, UsageBy, UsageFilter,
    UsageReport, UsageRow, Usd, now,
};
use bc_store::{NewUsage, Source, Store};
use serde_json::{Value, json};

use crate::core::State;
use crate::{Core, log};

/// Telemetry of a session that ended is still its own for this long: the last
/// export comes late.
const LATE_EXPORT: Duration = Duration::from_secs(10);
const CENT: i64 = 10_000_000;
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What a run of an agent used, and what it was for, from its start to its end.
#[derive(Default)]
pub(crate) struct Stint {
    pub usage: Usage,
    pub model: Option<String>,
    pub task: Option<i64>,
}

/// What the usage needs and that is not in the store.
#[derive(Default)]
pub(crate) struct Tracker {
    /// The last total of each cumulative point, by session, process and what it is.
    last: HashMap<(SessionId, u64, String), f64>,
    /// The task of each session whose flow ended, and when.
    ended: HashMap<SessionId, (i64, Instant)>,
}

impl Tracker {
    /// What a cumulative total adds to the one before it. A total that went
    /// down started again from zero.
    fn cumulative(&mut self, session: &str, run: u64, key: String, total: f64) -> f64 {
        let last = self.last.insert((session.to_owned(), run, key), total);
        match last {
            Some(last) if total >= last => total - last,
            _ => total,
        }
    }
}

/// What to show of a usage: what a person would tell apart.
fn visible(usage: &Usage) -> (Option<i64>, Option<u64>, u32) {
    (usage.cost.map(|cost| (cost.0 + CENT / 2) / CENT), usage.tokens.map(Tokens::total), usage.unknown)
}

/// Dollars as they are counted: `None` for what is not an amount.
fn cost(dollars: f64) -> Option<Usd> {
    Usd::from_dollars(dollars)
}

impl Core {
    /// The row of a run that ended: what it used, and what it was for.
    pub(crate) fn run_row(&self, agent: &Agent, stint: Stint) -> NewUsage {
        NewUsage {
            source: Source::Result,
            project: agent.project,
            session: agent.session.clone(),
            run: None,
            agent: Some(agent.id.clone()),
            plan: agent.plan.as_ref().map(|p| p.plan.clone()),
            stage: agent.plan.as_ref().and_then(|p| p.stage.clone()),
            task: stint.task,
            role: Some(agent.role.clone()),
            backend: agent.backend.clone(),
            model: agent.model.clone().or(stint.model),
            at: now(),
            version: VERSION.into(),
            usage: stint.usage,
        }
    }

    /// What a run of an agent says it used, so far. It is also shown.
    pub(crate) fn agent_spent(&self, state: &mut State, id: &str, usage: Usage, model: Option<String>) {
        let used = model.clone();
        if let Some(work) = state.work.get_mut(id) {
            work.add_spent(usage, model);
        }
        let Some(old) = state.snapshot.agent(id).cloned() else { return };
        let used_model = used.or(old.used_model.clone());
        let new = Agent { usage: old.usage + usage, used_model, ..old.clone() };
        if visible(&new.usage) != visible(&old.usage) || new.used_model != old.used_model {
            self.publish(state, Change::Agent(Box::new(new)));
        } else if let Some(slot) = state.snapshot.agents.iter_mut().find(|a| a.id == id) {
            // Not shown, but the end of the run adds to it.
            slot.usage = new.usage;
        }
    }

    /// The task of a session: the one of its flow while that is open, and for
    /// a moment after.
    pub(crate) fn task_for(&self, state: &State, session: &str, at: Instant) -> Option<i64> {
        if let Some(flow) = state.session_flow(session).and_then(|id| state.flows.get(&id)) {
            return flow.task_run;
        }
        let (task, ended) = state.usage.ended.get(session)?;
        (at.duration_since(*ended) <= LATE_EXPORT).then_some(*task)
    }

    /// What a session's telemetry said. Points of sessions that are not known
    /// are dropped.
    pub(crate) fn telemetry(&self, samples: Vec<Sample>) {
        let mut state = self.state();
        for sample in samples {
            let Some(session) = self.known_session(&state, &sample) else { continue };
            let Some(snapshot) = state.snapshot.session(&session).cloned() else { continue };
            let run = sample.run.unwrap_or_default();
            let task = self.task_for(&state, &session, Instant::now());
            match sample.signal {
                Signal::ToolDecision { tool, decision, source } => {
                    // What the user's own settings allow is not news.
                    if !(decision == "accept" && source == "config") {
                        let data = json!({"tool": tool, "decision": decision, "source": source});
                        self.record(snapshot.project, Some(&session), "claude.tool_decision", data);
                    }
                }
                Signal::ApiError { message } => {
                    self.record(
                        snapshot.project,
                        Some(&session),
                        "claude.api_error",
                        json!({"error": message}),
                    );
                }
                Signal::Cost { dollars, cumulative } => {
                    let key = format!("cost|{}", sample.model.as_deref().unwrap_or_default());
                    let added = if cumulative {
                        state.usage.cumulative(&session, run, key, dollars)
                    } else {
                        dollars
                    };
                    let usage = Usage { cost: cost(added), tokens: None, unknown: 0 };
                    self.telemetry_row(&mut state, &snapshot, &sample.model, run, task, usage);
                }
                Signal::Tokens { kind, count, cumulative } => {
                    let key = format!("tokens|{kind:?}|{}", sample.model.as_deref().unwrap_or_default());
                    let added =
                        if cumulative { state.usage.cumulative(&session, run, key, count) } else { count };
                    let added = added.max(0.) as u64;
                    let mut tokens = Tokens::default();
                    match kind {
                        TokenKind::Input => tokens.input = added,
                        TokenKind::Output => tokens.output = added,
                        TokenKind::CacheRead => tokens.cache_read = added,
                        TokenKind::CacheCreation => tokens.cache_write = added,
                    }
                    let usage = Usage { cost: None, tokens: Some(tokens), unknown: 0 };
                    self.telemetry_row(&mut state, &snapshot, &sample.model, run, task, usage);
                }
            }
        }
    }

    /// The session that a point is about, if it is one that is known.
    fn known_session(&self, state: &State, sample: &Sample) -> Option<SessionId> {
        if let Some(id) = &sample.session {
            return state.snapshot.session(id).is_some().then(|| id.clone());
        }
        let claude = sample.claude_session.as_deref()?;
        let session = state.snapshot.sessions.iter().find(|s| s.claude_id.as_deref() == Some(claude))?;
        Some(session.id.clone())
    }

    fn telemetry_row(
        &self,
        state: &mut State,
        session: &Session,
        model: &Option<String>,
        run: u64,
        task: Option<i64>,
        usage: Usage,
    ) {
        let row = NewUsage {
            source: Source::Otel,
            project: session.project,
            session: Some(session.id.clone()),
            run: Some(run as i64),
            agent: None,
            plan: session.plan.as_ref().map(|p| p.plan.clone()),
            stage: session.plan.as_ref().and_then(|p| p.stage.clone()),
            task,
            role: None,
            backend: "claude".into(),
            model: model.clone().or_else(|| session.live.model.clone()),
            at: now(),
            version: VERSION.into(),
            usage,
        };
        match self.store.add_telemetry(&row) {
            Ok(removed) => self.session_spent(state, &session.id, usage, removed),
            Err(e) => log!("saving the telemetry of {}: {e:#}", session.id),
        }
    }

    /// The cost in a status line is the total of its process. What it adds is
    /// counted, unless telemetry says it already.
    pub(crate) fn status_cost(&self, state: &mut State, id: &str, run: Option<u64>, payload: &Value) {
        let Some(total) = payload.pointer("/cost/total_cost_usd").and_then(Value::as_f64).and_then(cost)
        else {
            return;
        };
        let Some(session) = state.snapshot.session(id).cloned() else { return };
        let task = self.task_for(state, id, Instant::now());
        let row = NewUsage {
            source: Source::Status,
            project: session.project,
            session: Some(session.id.clone()),
            run: run.map(|run| run as i64),
            agent: None,
            plan: session.plan.as_ref().map(|p| p.plan.clone()),
            stage: session.plan.as_ref().and_then(|p| p.stage.clone()),
            task,
            role: None,
            backend: "claude".into(),
            model: session.live.model.clone(),
            at: now(),
            version: VERSION.into(),
            usage: Usage::default(),
        };
        match self.store.add_status_cost(&row, total) {
            Ok(added) if added.0 > 0 => {
                let usage = Usage { cost: Some(added), tokens: None, unknown: 0 };
                self.session_spent(state, id, usage, Usd::default());
            }
            Ok(_) => {}
            Err(e) => log!("saving the cost of {id}: {e:#}"),
        }
    }

    /// Adds what was used to the session, and tells the clients if it shows.
    /// Adds what was used, and takes away `removed`: the status line costs that
    /// telemetry replaced. Then the session shows what the store sums to.
    fn session_spent(&self, state: &mut State, id: &str, usage: Usage, removed: Usd) {
        let Some(old) = state.snapshot.session(id).cloned() else { return };
        let mut total = old.usage + usage;
        if removed.0 > 0 {
            total.cost = total.cost.map(|cost| cost - removed);
        }
        let new = Session { usage: total, ..old.clone() };
        if visible(&new.usage) != visible(&old.usage) {
            self.publish(state, Change::Session(Box::new(new)));
        } else if let Some(slot) = state.snapshot.sessions.iter_mut().find(|s| s.id == id) {
            // Not shown, but the next change has to add to it.
            slot.usage = new.usage;
        }
    }

    /// A model that chose memories used this. Nothing is shown of it.
    pub(crate) fn record_recall(&self, project: ProjectId, backend: &str, model: &str, usage: Usage) {
        let row = NewUsage {
            source: Source::Recall,
            project,
            session: None,
            run: None,
            agent: None,
            plan: None,
            stage: None,
            task: None,
            role: Some("memory".into()),
            backend: backend.into(),
            model: Some(model).filter(|model| !model.is_empty()).map(str::to_owned),
            at: now(),
            version: VERSION.into(),
            usage,
        };
        if let Err(e) = self.store.add_usage(&row) {
            log!("saving the recall of {project}: {e:#}");
        }
    }

    /// What the work cost, by what `by` says, with the labels to show.
    pub(crate) fn usage_report(&self, filter: UsageFilter, by: UsageBy) -> Result<UsageReport> {
        let rows = self.store.usage_report(&filter, by)?;
        let mut checks = self.store.check_report(&filter, by)?;
        let state = self.state();
        let tasks = self.store.task_run_titles()?;
        let names = Names { snapshot: &state.snapshot, tasks: &tasks };
        let mut report = UsageReport::default();
        for (key, usage) in rows {
            let label = names.label(by, key.as_deref());
            report.total = report.total + usage;
            let checks = checks.remove(&key);
            report.rows.push(UsageRow { key, label, usage, checks });
        }
        // Those whose agents could not even start used nothing.
        for (key, counts) in checks {
            let label = names.label(by, key.as_deref());
            report.rows.push(UsageRow { key, label, usage: Usage::default(), checks: Some(counts) });
        }
        Ok(report)
    }

    /// What the sessions and the agents used before this core started.
    pub(crate) fn restore_usage(store: &Store, snapshot: &mut Snapshot) -> Result<()> {
        let sessions = store.session_usages()?;
        for session in &mut snapshot.sessions {
            session.usage = sessions.get(&session.id).copied().unwrap_or_default();
        }
        let agents = store.agent_usages()?;
        for agent in &mut snapshot.agents {
            agent.usage = agents.get(&agent.id).copied().unwrap_or_default();
        }
        Ok(())
    }

    /// The idle time that a headless agent may have: from the settings, unless
    /// the config says otherwise. Zero is for ever.
    pub(crate) fn idle_timeout(&self) -> Option<Duration> {
        crate::settings::idle_of(self.config.idle_timeout, self.settings().agent_idle_minutes)
    }

    /// Remembers the task of a flow that ended, for the last exports of its session.
    pub(crate) fn task_ended(state: &mut State, session: &str, task: i64) {
        state.usage.ended.insert(session.to_owned(), (task, Instant::now()));
    }
}

/// How each kind of key is called.
struct Names<'a> {
    snapshot: &'a Snapshot,
    tasks: &'a HashMap<i64, String>,
}

impl Names<'_> {
    fn label(&self, by: UsageBy, key: Option<&str>) -> String {
        let Some(key) = key else {
            return match by {
                UsageBy::Plan => "No plan",
                UsageBy::Stage => "No stage",
                UsageBy::Task => "No task",
                UsageBy::Role => "No role",
                UsageBy::Model => "Default model",
                UsageBy::Version => "Before versions were recorded",
                UsageBy::Session | UsageBy::Agent => "Removed, or none",
                UsageBy::Day | UsageBy::Project => "",
            }
            .into();
        };
        let known = |found: Option<String>| found.unwrap_or_else(|| "Removed".into());
        match by {
            UsageBy::Day => key.into(),
            UsageBy::Project => {
                known(key.parse::<ProjectId>().ok().and_then(|id| self.project(id)).map(|p| p.name.clone()))
            }
            UsageBy::Plan => known(self.snapshot.plan(key).map(|p| p.label().to_owned())),
            UsageBy::Stage => known(self.stage_label(key)),
            UsageBy::Task => known(key.parse::<i64>().ok().and_then(|id| self.tasks.get(&id).cloned())),
            UsageBy::Session => known(self.snapshot.session(key).map(|s| s.label().to_owned())),
            UsageBy::Agent => known(self.snapshot.agent(key).map(|a| a.title.clone())),
            UsageBy::Role | UsageBy::Model | UsageBy::Version => key.into(),
        }
    }

    /// "Plan / Stage", with the titles.
    fn stage_label(&self, key: &str) -> Option<String> {
        let (plan, stage) = key.split_once('/')?;
        let plan = self.snapshot.plan(plan)?;
        let title = plan.spec.stages.iter().find(|s| s.id == stage)?.title.as_str();
        let title = if title.is_empty() { stage } else { title };
        Some(format!("{} / {title}", plan.label()))
    }

    fn project(&self, id: ProjectId) -> Option<&Project> {
        self.snapshot.project(id)
    }
}

/// What the end of a run adds to its agent beyond what is already shown: the
/// unknown count, which the store sums from the rows. A run that did not say
/// its cost counts as unknown.
pub(crate) fn unknown_run(row: &NewUsage) -> Usage {
    Usage { unknown: u32::from(row.usage.cost.is_none()), ..Usage::default() }
}
