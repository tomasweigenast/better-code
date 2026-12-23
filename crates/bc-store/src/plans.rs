//! Plans, and who works for them.

use anyhow::{Context, Result, bail};
use bc_proto::{Agent, PlanId, PlanRef, ProjectId, now};
use rusqlite::{OptionalExtension, Row, params};
use serde_json::Value;

use crate::agents::{COLUMNS, read_agent};
use crate::{Store, projects, removed};

/// A plan as it was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredPlan {
    pub id: PlanId,
    pub state: Value,
}

impl Store {
    /// Oldest first.
    pub fn plans(&self) -> Result<Vec<StoredPlan>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached("SELECT id, state FROM plans ORDER BY created_at, rowid")?;
        let mut rows = query.query([])?;
        let mut plans = vec![];
        while let Some(row) = rows.next()? {
            let (id, state): (String, String) = (row.get(0)?, row.get(1)?);
            let state = serde_json::from_str(&state).with_context(|| format!("the plan {id} is damaged"))?;
            plans.push(StoredPlan { id, state });
        }
        Ok(plans)
    }

    /// Creates it, or replaces the one with that id and forgets what was done
    /// for it.
    pub fn add_plan(&self, id: &str, project: ProjectId, source: &str, state: &Value) -> Result<()> {
        self.write(|db| {
            db.execute("DELETE FROM plans WHERE id = ?1", [id])?;
            let added = db.execute(
                "INSERT INTO plans (id, project, source, state, created_at, saved_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![id, project, source, state.to_string(), now()],
            );
            match added {
                Err(e) if removed(&e) => bail!(projects::no_project(project)),
                added => added.map(drop).context("cannot save the plan"),
            }
        })
    }

    pub fn save_plan(&self, id: &str, state: &Value) -> Result<()> {
        let conn = self.conn.lock();
        let saved = conn
            .prepare_cached("UPDATE plans SET state = ?2, saved_at = ?3 WHERE id = ?1")?
            .execute(params![id, state.to_string(), now()])
            .with_context(|| format!("cannot save the plan {id}"))?;
        anyhow::ensure!(saved == 1, "cannot save the plan {id}: it was removed");
        Ok(())
    }

    /// The `plan.yml` that was submitted.
    pub fn plan_source(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        Ok(conn.query_row("SELECT source FROM plans WHERE id = ?1", [id], |r| r.get(0)).optional()?)
    }

    /// With the flows of its stages. Does nothing if it is not there.
    pub fn delete_plan(&self, id: &str) -> Result<()> {
        self.conn.lock().execute("DELETE FROM plans WHERE id = ?1", [id])?;
        Ok(())
    }

    /// The agents that worked for a plan, or for one of its stages, oldest first.
    pub fn plan_agents(&self, plan: &str, stage: Option<&str>) -> Result<Vec<Agent>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM agents WHERE plan = ?1 AND (?2 IS NULL OR stage = ?2)
             ORDER BY started_at, rowid"
        ))?;
        let mut rows = query.query(params![plan, stage])?;
        let mut agents = vec![];
        while let Some(row) = rows.next()? {
            agents.push(read_agent(row)?);
        }
        Ok(agents)
    }
}

/// From the columns of the plan and of its stage.
pub(crate) fn read_plan_ref(r: &Row, plan: usize) -> rusqlite::Result<Option<PlanRef>> {
    let stage = r.get(plan + 1)?;
    Ok(r.get::<_, Option<String>>(plan)?.map(|plan| PlanRef { plan, stage }))
}
