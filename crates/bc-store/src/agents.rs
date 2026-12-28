//! Headless agents, what they did, and the backends that run them.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail};
use bc_domain::redact::redact;
use bc_proto::{Agent, AgentStatus, Delegated, Entry, Millis, Usage, What};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::plans::read_plan_ref;
use crate::{Store, json, path_text, removed};

pub(crate) const COLUMNS: &str = "id, project, session, role, title, cwd, backend, model, effort, status, started_at, ended_at, plan, stage, delegated";

impl Store {
    /// Those that work and the last `ended` that did, oldest first. All
    /// without `doing`.
    pub fn agents(&self, ended: usize) -> Result<Vec<Agent>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM agents WHERE ended_at IS NULL OR id IN
                 (SELECT id FROM agents WHERE ended_at IS NOT NULL ORDER BY ended_at DESC, rowid DESC LIMIT ?1)
             ORDER BY started_at, rowid"
        ))?;
        let mut rows = query.query([i64::try_from(ended).unwrap_or(i64::MAX)])?;
        let mut agents = vec![];
        while let Some(row) = rows.next()? {
            agents.push(read_agent(row)?);
        }
        Ok(agents)
    }

    pub fn agent(&self, id: &str) -> Result<Option<Agent>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!("SELECT {COLUMNS} FROM agents WHERE id = ?1"))?;
        let mut rows = query.query([id])?;
        rows.next()?.map(read_agent).transpose()
    }

    /// What an agent answered at the end.
    pub fn agent_answer(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        let answer = conn.query_row("SELECT answer FROM agents WHERE id = ?1", [id], |r| r.get(0));
        Ok(answer.optional()?.flatten())
    }

    pub fn add_agent(&self, a: &Agent, brief: &str) -> Result<()> {
        let added = self.conn.lock().execute(
            &format!(
                "INSERT INTO agents ({COLUMNS}, brief)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
            ),
            params![
                a.id,
                a.project,
                a.session,
                a.role,
                a.title,
                path_text(&a.cwd)?,
                a.backend,
                a.model,
                a.effort,
                status(a)?,
                a.started_at,
                a.ended_at,
                a.plan.as_ref().map(|p| &p.plan),
                a.plan.as_ref().map(|p| &p.stage),
                delegated(a.delegated),
                redact(brief)
            ],
        );
        match added {
            Err(e) if removed(&e) => bail!("cannot save the agent: its project was removed"),
            added => added.map(drop).context("cannot save the agent"),
        }
    }

    /// Saves what changes while it works. Without an `answer`, keeps the one
    /// that it has.
    pub fn save_agent(&self, a: &Agent, answer: Option<&str>) -> Result<()> {
        save_agent_in(&self.conn.lock(), a, answer)
    }

    /// With its transcript. False if it is not there.
    pub fn delete_agent(&self, id: &str) -> Result<bool> {
        Ok(self.conn.lock().execute("DELETE FROM agents WHERE id = ?1", [id])? > 0)
    }

    /// Adds to a transcript, which has `seq` entries. What an agent reads and
    /// runs can have secrets: they are not kept.
    pub fn add_entries(&self, agent: &str, seq: u64, entries: &[Entry]) -> Result<()> {
        self.write(|db| {
            let mut insert = db.prepare_cached(
                "INSERT INTO transcript_entries (agent, seq, at, what) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (seq, entry) in (seq..).zip(entries) {
                insert.execute(params![
                    agent,
                    seq as i64,
                    entry.at,
                    serde_json::to_string(&without_secrets(&entry.what))?
                ])?;
            }
            Ok(())
        })
    }

    /// The entries of a transcript after the first `seq`. Stops once they take
    /// `max` bytes, so it may take several calls.
    pub fn entries(&self, agent: &str, seq: u64, max: usize) -> Result<Vec<Entry>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT at, what FROM transcript_entries WHERE agent = ?1 AND seq >= ?2 ORDER BY seq",
        )?;
        let mut rows = query.query(params![agent, seq as i64])?;
        let (mut entries, mut size) = (vec![], 0);
        while let Some(row) = rows.next()? {
            let what: String = row.get(1)?;
            size += what.len();
            // Always one at least, however long.
            if size > max && !entries.is_empty() {
                break;
            }
            let what = json(&what).with_context(|| format!("the transcript of {agent} is damaged"))?;
            entries.push(Entry { at: row.get(0)?, what });
        }
        Ok(entries)
    }

    /// Forgets the agents that ended, and the questions that were closed,
    /// before a moment. Those of a plan stay as long as it does.
    /// Of the agents of a plan that is over, only the transcripts go: the plan
    /// still lists them.
    pub fn forget_agents(&self, before: Millis) -> Result<()> {
        self.write(|db| {
            let over = "SELECT id FROM plans WHERE json_extract(state, '$.plan.status') = 'done'";
            db.execute(
                &format!(
                    "DELETE FROM transcript_entries WHERE agent IN
                         (SELECT id FROM agents WHERE ended_at < ?1 AND plan IN ({over}))"
                ),
                [before],
            )?;
            db.execute("DELETE FROM agents WHERE ended_at < ?1 AND plan IS NULL", [before])?;
            db.execute("DELETE FROM questions WHERE closed_at < ?1", [before])?;
            Ok(())
        })
    }

    /// The configuration of each backend, by name.
    pub fn backends(&self) -> Result<BTreeMap<String, Value>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached("SELECT name, spec FROM backends")?;
        let mut rows = query.query([])?;
        let mut backends = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let spec = json(&row.get::<_, String>(1)?)
                .with_context(|| format!("the saved backend \"{name}\" is damaged"))?;
            backends.insert(name, spec);
        }
        Ok(backends)
    }

    /// None deletes it.
    pub fn set_backend(&self, name: &str, spec: Option<&Value>) -> Result<()> {
        let conn = self.conn.lock();
        match spec {
            Some(spec) => {
                conn.execute("REPLACE INTO backends (name, spec) VALUES (?1, ?2)", [name, &spec.to_string()])
            }
            None => conn.execute("DELETE FROM backends WHERE name = ?1", [name]),
        }?;
        Ok(())
    }

    /// The prompts that the user changed.
    pub fn prompt_overrides(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached("SELECT key, text FROM prompt_overrides")?;
        let prompts = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(prompts.collect::<rusqlite::Result<_>>()?)
    }
}

/// Saves what changes while an agent works, in `db`.
fn status(a: &Agent) -> Result<String> {
    let status = match &a.status {
        AgentStatus::Stalled { reason, detail } => {
            AgentStatus::Stalled { reason: *reason, detail: redact(detail) }
        }
        AgentStatus::Failed { error } => AgentStatus::Failed { error: redact(error) },
        status => status.clone(),
    };
    Ok(serde_json::to_string(&status)?)
}

fn delegated(delegated: Delegated) -> &'static str {
    match delegated {
        Delegated::No => "no",
        Delegated::Yes => "yes",
        Delegated::Notify => "notify",
    }
}

fn without_secrets(what: &What) -> What {
    match what {
        What::Note { text } => What::Note { text: redact(text) },
        What::Phase { text } => What::Phase { text: redact(text) },
        What::Brief { role, text } => What::Brief { role: role.clone(), text: redact(text) },
        What::Text { text } => What::Text { text: redact(text) },
        What::Tool { id, name, summary, input } => {
            What::Tool { id: id.clone(), name: name.clone(), summary: redact(summary), input: redact(input) }
        }
        What::ToolResult { id, output, error } => {
            What::ToolResult { id: id.clone(), output: redact(output), error: *error }
        }
        What::Output { text } => What::Output { text: redact(text) },
    }
}

pub(crate) fn save_agent_in(db: &Connection, a: &Agent, answer: Option<&str>) -> Result<()> {
    db.prepare_cached(
        "UPDATE agents SET backend = ?2, model = ?3, effort = ?4, status = ?5, ended_at = ?6,
             answer = coalesce(?7, answer), delegated = ?8
         WHERE id = ?1",
    )?
    .execute(params![
        a.id,
        a.backend,
        a.model,
        a.effort,
        status(a)?,
        a.ended_at,
        answer.map(redact),
        delegated(a.delegated)
    ])?;
    Ok(())
}

pub(crate) fn read_agent(r: &Row) -> Result<Agent> {
    let id: String = r.get(0)?;
    let status = json(&r.get::<_, String>(9)?).with_context(|| format!("agent {id} is damaged"))?;
    Ok(Agent {
        id,
        project: r.get(1)?,
        session: r.get(2)?,
        plan: read_plan_ref(r, 12)?,
        role: r.get(3)?,
        title: r.get(4)?,
        cwd: r.get::<_, String>(5)?.into(),
        backend: r.get(6)?,
        model: r.get(7)?,
        effort: r.get(8)?,
        status,
        doing: None,
        used_model: None,
        usage: Usage::default(),
        started_at: r.get(10)?,
        ended_at: r.get(11)?,
        stalled_at: None,
        background: vec![],
        waits: false,
        delegated: match r.get::<_, String>(14)?.as_str() {
            "yes" => Delegated::Yes,
            "notify" => Delegated::Notify,
            _ => Delegated::No,
        },
    })
}
