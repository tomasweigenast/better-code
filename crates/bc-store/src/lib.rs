//! The only database of better-code. One process opens it (`bcode core`) and
//! shares the [`Store`] between its threads.
//!
//! Error messages reach the user as they are.

mod agents;
mod config;
mod db;
mod memory;
mod messages;
mod plans;
mod projects;
mod questions;
#[cfg(test)]
mod retention;
#[cfg(test)]
mod tests;
mod usage;
mod workflow;

use std::path::Path;

use anyhow::{Context, Result, bail};
use bc_proto::{Live, Millis, ProjectId, Session, SessionId, SessionKind, SessionStatus, Usage, now};
use parking_lot::Mutex;
use rusqlite::{Connection, ErrorCode, OptionalExtension, Params, Row, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use config::ConfigImport;
pub use memory::{MemoryFile, MemoryJob, MemoryUse, MemoryUses, TextSearch};
pub use plans::StoredPlan;
pub use projects::FolderSpec;
pub use questions::Outcome;
pub use usage::{NewUsage, Source};

pub struct Store {
    conn: Mutex<Connection>,
}

/// An entry of the activity log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredEvent {
    pub id: i64,
    pub at: Millis,
    /// May be gone already, like the session.
    pub project: Option<ProjectId>,
    pub session: Option<SessionId>,
    pub kind: String,
    pub data: Value,
}

impl Store {
    /// Creates the database, or updates it to this version.
    pub fn open(path: &Path) -> Result<Store> {
        Ok(Store { conn: Mutex::new(db::open(path, db::MIGRATIONS)?) })
    }

    /// Runs `f` in a transaction, undone if it fails.
    fn write<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let result = f(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    /// Oldest first, all with an empty `live`.
    pub fn sessions(&self) -> Result<Vec<Session>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT id, project, folder, kind, name, title, cwd, status, exit_code, claude_id, started_at, ended_at, plan, stage
             FROM sessions ORDER BY started_at, rowid",
        )?;
        let mut rows = query.query([])?;
        let mut sessions = vec![];
        while let Some(row) = rows.next()? {
            sessions.push(read_session(row)?);
        }
        Ok(sessions)
    }

    /// Creates or replaces it. `live` is not kept.
    pub fn save_session(&self, s: &Session) -> Result<()> {
        let kind = match s.kind {
            SessionKind::Claude => "claude",
            SessionKind::Shell => "shell",
        };
        let (status, code) = match s.status {
            SessionStatus::Running => ("running", None),
            SessionStatus::Ended { code } => ("ended", Some(code)),
            SessionStatus::Interrupted => ("interrupted", None),
        };
        let cwd = path_text(&s.cwd)?;
        let conn = self.conn.lock();
        let saved = conn
            .prepare_cached(
                "INSERT INTO sessions (id, project, folder, kind, name, title, cwd, status, exit_code, claude_id, started_at, ended_at, plan, stage)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT (id) DO UPDATE SET
                     project = excluded.project, folder = excluded.folder, kind = excluded.kind,
                     name = excluded.name, title = excluded.title, cwd = excluded.cwd,
                     status = excluded.status, exit_code = excluded.exit_code, claude_id = excluded.claude_id,
                     started_at = excluded.started_at, ended_at = excluded.ended_at,
                     plan = excluded.plan, stage = excluded.stage",
            )?
            .execute(params![
                s.id, s.project, s.folder, kind, s.name, s.title, cwd, status, code, s.claude_id, s.started_at,
                s.ended_at, s.plan.as_ref().map(|p| &p.plan), s.plan.as_ref().map(|p| &p.stage)
            ]);
        match saved {
            Err(e) if removed(&e) => {
                bail!("cannot save session {}: its project or folder was removed", s.id)
            }
            saved => saved.map(drop).with_context(|| format!("cannot save session {}", s.id)),
        }
    }

    /// Does nothing if it is not there.
    pub fn delete_session(&self, id: &str) -> Result<()> {
        self.conn.lock().execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<Value>> {
        self.value(key, "SELECT value FROM settings WHERE key = ?1", [key])
    }

    /// None deletes it.
    pub fn set_setting(&self, key: &str, value: Option<&Value>) -> Result<()> {
        let conn = self.conn.lock();
        match value {
            Some(v) => {
                conn.execute("REPLACE INTO settings (key, value) VALUES (?1, ?2)", [key, &v.to_string()])
            }
            None => conn.execute("DELETE FROM settings WHERE key = ?1", [key]),
        }?;
        Ok(())
    }

    pub fn project_setting(&self, p: ProjectId, key: &str) -> Result<Option<Value>> {
        self.value(key, "SELECT value FROM project_settings WHERE project = ?1 AND key = ?2", params![p, key])
    }

    /// None deletes it.
    pub fn set_project_setting(&self, p: ProjectId, key: &str, value: Option<&Value>) -> Result<()> {
        let conn = self.conn.lock();
        let Some(value) = value else {
            conn.execute("DELETE FROM project_settings WHERE project = ?1 AND key = ?2", params![p, key])?;
            return Ok(());
        };
        let set = conn.execute(
            "REPLACE INTO project_settings (project, key, value) VALUES (?1, ?2, ?3)",
            params![p, key, value.to_string()],
        );
        match set {
            Err(e) if removed(&e) => {
                bail!(projects::no_project(p))
            }
            set => Ok(set.map(drop)?),
        }
    }

    /// Something a UI saved, such as a window layout.
    pub fn ui(&self, key: &str) -> Result<Option<Value>> {
        self.value(key, "SELECT value FROM ui_state WHERE key = ?1", [key])
    }

    pub fn set_ui(&self, key: &str, value: &Value) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("REPLACE INTO ui_state (key, value) VALUES (?1, ?2)", [key, &value.to_string()])?;
        Ok(())
    }

    fn value(&self, key: &str, sql: &str, params: impl Params) -> Result<Option<Value>> {
        let text: Option<String> = self.conn.lock().query_row(sql, params, |r| r.get(0)).optional()?;
        let value = text.map(|t| serde_json::from_str(&t)).transpose();
        value.with_context(|| format!("the saved value of \"{key}\" is damaged"))
    }

    pub fn add_event(
        &self,
        project: Option<ProjectId>,
        session: Option<&str>,
        kind: &str,
        data: &Value,
    ) -> Result<()> {
        self.conn
            .lock()
            .prepare_cached(
                "INSERT INTO events (at, project, session, kind, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![now(), project, session, kind, data.to_string()])?;
        Ok(())
    }

    /// Newest first: the last `limit`, or those just older than the event
    /// `before`. Without a project, the events of all.
    pub fn events(
        &self,
        project: Option<ProjectId>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<StoredEvent>> {
        let conn = self.conn.lock();
        let filter = if project.is_some() { "project = ?3 AND" } else { "?3 IS NULL AND" };
        let mut query = conn.prepare_cached(&format!(
            "SELECT id, at, project, session, kind, data FROM events
             WHERE {filter} id < ?1 ORDER BY id DESC LIMIT ?2"
        ))?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut rows = query.query(params![before.unwrap_or(i64::MAX), limit, project])?;
        let mut events = vec![];
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            events.push(StoredEvent {
                id,
                at: r.get(1)?,
                project: r.get(2)?,
                session: r.get(3)?,
                kind: r.get(4)?,
                data: serde_json::from_str(&r.get::<_, String>(5)?)
                    .with_context(|| format!("event {id} is damaged"))?,
            });
        }
        Ok(events)
    }

    /// Deletes the events from before a moment, and says how many.
    pub fn prune_events(&self, older_than: Millis) -> Result<usize> {
        Ok(self.conn.lock().execute("DELETE FROM events WHERE at < ?1", [older_than])?)
    }
}

fn read_session(r: &Row) -> Result<Session> {
    let id: String = r.get(0)?;
    let kind = match r.get::<_, String>(3)?.as_str() {
        "claude" => SessionKind::Claude,
        "shell" => SessionKind::Shell,
        other => bail!("session {id} has an unknown kind: {other}"),
    };
    let status = match r.get::<_, String>(7)?.as_str() {
        "running" => SessionStatus::Running,
        "ended" => SessionStatus::Ended { code: r.get::<_, Option<u32>>(8)?.unwrap_or_default() },
        "interrupted" => SessionStatus::Interrupted,
        other => bail!("session {id} has an unknown status: {other}"),
    };
    Ok(Session {
        id,
        project: r.get(1)?,
        folder: r.get(2)?,
        kind,
        name: r.get(4)?,
        title: r.get(5)?,
        cwd: r.get::<_, String>(6)?.into(),
        status,
        claude_id: r.get(9)?,
        plan: plans::read_plan_ref(r, 12)?,
        usage: Usage::default(),
        started_at: r.get(10)?,
        ended_at: r.get(11)?,
        live: Live::default(),
    })
}

/// Whether something was not saved because it belongs to what is gone.
fn removed(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
}

fn json<T: DeserializeOwned>(text: &str) -> Result<T> {
    Ok(serde_json::from_str(text)?)
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().with_context(|| format!("{} can't be used: its name is not valid UTF-8", path.display()))
}
