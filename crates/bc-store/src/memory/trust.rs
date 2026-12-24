//! What says whether a memory can still be trusted: the files that it names,
//! as they were when it was last taken for true, and how much it is used.

use std::collections::HashMap;

use anyhow::Result;
use bc_proto::{FolderId, Memory, MemoryId, Millis, ProjectId, now};
use rusqlite::{Connection, params};

use super::{MEMORY, bump, collect, in_project};
use crate::Store;

/// A file that a memory names, and what it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryFile {
    pub folder: FolderId,
    /// From the folder.
    pub path: String,
    pub hash: String,
}

/// What happened with a memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryUse {
    /// It was given to an agent or a session.
    Shown,
    /// Somebody asked for it.
    Opened,
}

impl MemoryUse {
    fn name(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::Opened => "opened",
        }
    }
}

/// How many times a memory was shown, of those that are kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryUses {
    pub shown: usize,
    pub last: Option<Millis>,
    /// Since when they are counted.
    pub since: Millis,
}

impl Store {
    pub fn add_memory_uses(&self, memories: &[MemoryId], how: MemoryUse) -> Result<()> {
        self.write(|db| {
            let mut add =
                db.prepare_cached("INSERT INTO memory_uses (memory, at, how) VALUES (?1, ?2, ?3)")?;
            for memory in memories {
                add.execute(params![memory, now(), how.name()])?;
            }
            Ok(())
        })
    }

    /// Forgets the uses before a moment.
    pub fn prune_memory_uses(&self, before: Millis) -> Result<()> {
        self.conn.lock().execute("DELETE FROM memory_uses WHERE at < ?1", [before])?;
        Ok(())
    }

    /// The uses of each memory of a project.
    pub fn memory_uses(&self, project: ProjectId) -> Result<HashMap<MemoryId, MemoryUses>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT m.id, count(u.at), max(u.at), coalesce(m.uses_since, m.created_at)
             FROM memories m LEFT JOIN memory_uses u ON u.memory = m.id AND u.how = 'shown'
             WHERE m.project = ?1 AND m.removed_at IS NULL GROUP BY m.id",
        )?;
        let mut rows = query.query([project])?;
        let mut uses = HashMap::new();
        while let Some(r) = rows.next()? {
            let shown = usize::try_from(r.get::<_, i64>(1)?)?;
            uses.insert(r.get(0)?, MemoryUses { shown, last: r.get(2)?, since: r.get(3)? });
        }
        Ok(uses)
    }

    /// The memories whose files were not noted since they were written, of one
    /// project or of all.
    pub fn memories_without_files(&self, project: Option<ProjectId>) -> Result<Vec<Memory>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {MEMORY} FROM memories m
             WHERE m.files_at IS NULL AND m.removed_at IS NULL AND (?1 IS NULL OR m.project = ?1) ORDER BY m.id"
        ))?;
        collect(query.query([project])?)
    }

    /// Notes the files of a memory. Nothing happens if it says something else
    /// by now: whoever changed it notes them.
    pub fn note_memory_files(&self, memory: &Memory, files: &[MemoryFile]) -> Result<()> {
        self.write(|db| set_files(db, memory, files))
    }

    /// The same because the user says that it is still true.
    pub fn confirm_memory(&self, memory: &Memory, files: &[MemoryFile]) -> Result<()> {
        self.write(|db| {
            in_project(db, memory.project, memory.id, false)?;
            set_files(db, memory, files)?;
            bump(db, memory.project)
        })
    }

    pub fn memory_files(&self, memory: MemoryId) -> Result<Vec<MemoryFile>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT folder, path, hash FROM memory_files WHERE memory = ?1 ORDER BY folder, path",
        )?;
        let files = query.query_map([memory], |r| {
            Ok(MemoryFile { folder: r.get(0)?, path: r.get(1)?, hash: r.get(2)? })
        })?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }
}

fn set_files(db: &Connection, memory: &Memory, files: &[MemoryFile]) -> Result<()> {
    let noted = db.execute(
        "UPDATE memories SET files_at = ?3 WHERE id = ?1 AND revision = ?2",
        params![memory.id, memory.revision, now()],
    )?;
    if noted == 0 {
        return Ok(());
    }
    db.execute("DELETE FROM memory_files WHERE memory = ?1", [memory.id])?;
    for MemoryFile { folder, path, hash } in files {
        db.execute(
            "INSERT OR IGNORE INTO memory_files (memory, folder, path, hash) VALUES (?1, ?2, ?3, ?4)",
            params![memory.id, folder, path, hash],
        )?;
    }
    Ok(())
}

/// What a memory says now was not compared with any file.
pub(super) fn forget_files(db: &Connection, memory: MemoryId) -> Result<()> {
    db.execute("UPDATE memories SET files_at = NULL WHERE id = ?1", [memory])?;
    db.execute("DELETE FROM memory_files WHERE memory = ?1", [memory])?;
    Ok(())
}
