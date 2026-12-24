//! What says whether a memory can still be trusted: the files that it names,
//! as they were when it was last taken for true.

use anyhow::Result;
use bc_proto::{FolderId, Memory, MemoryId, ProjectId, now};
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

impl Store {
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
