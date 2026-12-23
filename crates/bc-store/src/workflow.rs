//! The queues of tasks, and what the sessions do with the ones they took.

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{Flow, FlowId, ProjectConfig, ProjectId, Task, TaskId, now};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::{Store, projects, removed};

/// In `project_settings`. Also written in the query that loads the projects.
pub(crate) const CONFIG: &str = "config";

impl Store {
    pub fn set_config(&self, project: ProjectId, config: &ProjectConfig) -> Result<()> {
        self.set_project_setting(project, CONFIG, Some(&serde_json::to_value(config)?))
    }

    /// The queues of all projects, each one in order.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT id, project, session, text, created_at FROM tasks ORDER BY project, position",
        )?;
        let tasks = query.query_map([], read_task)?;
        Ok(tasks.collect::<rusqlite::Result<_>>()?)
    }

    /// At the end of the queue.
    pub fn add_task(&self, project: ProjectId, text: &str, session: Option<&str>) -> Result<Task> {
        self.write(|db| {
            let text = valid_text(text)?;
            check_session(db, project, session)?;
            let added = db.execute(
                "INSERT INTO tasks (project, session, text, position, created_at)
                 SELECT ?1, ?2, ?3, coalesce(max(position), 0) + 1, ?4 FROM tasks WHERE project = ?1",
                params![project, session, text, now()],
            );
            match added {
                Err(e) if removed(&e) => bail!(projects::no_project(project)),
                added => added.context("cannot save the task")?,
            };
            load(db, db.last_insert_rowid())
        })
    }

    pub fn update_task(&self, id: TaskId, text: &str, session: Option<&str>) -> Result<Task> {
        self.write(|db| {
            check_session(db, load(db, id)?.project, session)?;
            db.execute(
                "UPDATE tasks SET text = ?2, session = ?3 WHERE id = ?1",
                params![id, valid_text(text)?, session],
            )?;
            load(db, id)
        })
    }

    /// Makes it the number `to` of its queue, from 0, or the last one.
    pub fn move_task(&self, id: TaskId, to: usize) -> Result<Task> {
        self.write(|db| {
            let task = load(db, id)?;
            let mut query = db.prepare_cached("SELECT id FROM tasks WHERE project = ?1 ORDER BY position")?;
            let ids = query.query_map([task.project], |r| r.get(0))?;
            let mut ids: Vec<TaskId> = ids.collect::<rusqlite::Result<_>>()?;
            ids.retain(|other| *other != id);
            ids.insert(to.min(ids.len()), id);
            for (position, id) in (1_i64..).zip(ids) {
                db.execute("UPDATE tasks SET position = ?2 WHERE id = ?1", params![id, position])?;
            }
            Ok(task)
        })
    }

    /// Returns what it was.
    pub fn remove_task(&self, id: TaskId) -> Result<Task> {
        self.write(|db| {
            let task = load(db, id)?;
            db.execute("DELETE FROM tasks WHERE id = ?1", [id])?;
            Ok(task)
        })
    }

    pub fn flows(&self) -> Result<Vec<(FlowId, Value)>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached("SELECT id, state FROM flows ORDER BY id")?;
        let mut rows = query.query([])?;
        let mut flows = vec![];
        while let Some(r) = rows.next()? {
            let (id, state): (String, String) = (r.get(0)?, r.get(1)?);
            let state = serde_json::from_str(&state).with_context(|| format!("the flow {id} is damaged"))?;
            flows.push((id, state));
        }
        Ok(flows)
    }

    /// Creates or replaces a flow, with what is needed to go on with it.
    /// `took` is the task that it starts with, which leaves the queue at the
    /// same time.
    pub fn save_flow(&self, flow: &Flow, state: &Value, took: Option<TaskId>) -> Result<()> {
        self.write(|db| {
            if let Some(task) = took {
                let taken = db.execute("DELETE FROM tasks WHERE id = ?1", [task])?;
                ensure!(taken == 1, no_task(task));
            }
            let plan = flow.plan.as_ref().map(|plan| &plan.plan);
            // The one of a stage outlives the session that does it.
            let session = flow.session.as_ref().filter(|_| plan.is_none());
            let saved = db
                .prepare_cached(
                    "INSERT INTO flows (id, session, plan, state, saved_at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (id) DO UPDATE SET state = excluded.state, saved_at = excluded.saved_at",
                )?
                .execute(params![flow.id, session, plan, state.to_string(), now()]);
            match saved {
                Err(e) if removed(&e) => {
                    bail!("cannot save the flow {}: what it belongs to was removed", flow.id)
                }
                saved => saved.map(drop).context("cannot save the flow"),
            }
        })
    }

    /// Does nothing if it is not there.
    pub fn delete_flow(&self, id: &str) -> Result<()> {
        self.conn.lock().execute("DELETE FROM flows WHERE id = ?1", [id])?;
        Ok(())
    }
}

fn load(db: &Connection, id: TaskId) -> Result<Task> {
    let task = db
        .prepare_cached("SELECT id, project, session, text, created_at FROM tasks WHERE id = ?1")?
        .query_row([id], read_task)
        .optional()?;
    task.with_context(|| no_task(id))
}

fn read_task(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task { id: r.get(0)?, project: r.get(1)?, session: r.get(2)?, text: r.get(3)?, created_at: r.get(4)? })
}

fn no_task(id: TaskId) -> String {
    format!("there is no task t{id} in the queue")
}

fn valid_text(text: &str) -> Result<&str> {
    let text = text.trim();
    ensure!(!text.is_empty(), "the task is empty");
    Ok(text)
}

fn check_session(db: &Connection, project: ProjectId, session: Option<&str>) -> Result<()> {
    let Some(session) = session else { return Ok(()) };
    let sql = "SELECT 1 FROM sessions WHERE id = ?1 AND project = ?2 AND kind = 'claude'";
    let found = db.query_row(sql, params![session, project], |_| Ok(())).optional()?;
    found.with_context(|| format!("there is no Claude session {session} in the project"))
}
