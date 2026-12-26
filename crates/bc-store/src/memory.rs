//! What each project remembers: its memories and their revisions, the
//! proposals that wait for the user, the search over them, and the work that
//! is not read for memories yet.
//!
//! The store keeps what it is given: drafts are cleaned by `bc-domain` before
//! they arrive. Every change is one transaction, and the search index moves
//! with it. Ids of another project are not found.

mod trust;

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::memory::{
    FILL_BELOW, PHRASE_RESULTS, Phrase, TextQueries, index_words, kind_name, parse_kind, phrase_match,
    text_queries, title_key, word_weight,
};
use bc_proto::{
    FolderId, Memory, MemoryDraft, MemoryId, MemoryKeywords, MemoryKind, MemoryRevision, MemorySource,
    Millis, PlanRef, ProjectId, ProjectMemory, Proposal, ProposalId, Proposed, Provenance, SessionId, Trust,
    now,
};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::plans::read_plan_ref;
use crate::projects::no_project;
use crate::{Store, StoredEvent};

use trust::forget_files;
pub use trust::{MemoryFile, MemoryUse, MemoryUses};

/// The columns of a memory, in the order [`read_memory`] reads them.
const MEMORY: &str = "m.id, m.project, m.folder, m.kind, m.title, m.content, m.topic, m.pinned, m.revision,
    m.author, m.source, m.session, m.agent, m.plan, m.stage, m.created_at, m.updated_at, m.keywords";

/// The result of a text search. `strict` is how many memories the strict
/// search found, before it was filled: fewer than `WEAK_BELOW` is weak.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextSearch {
    pub memories: Vec<Memory>,
    pub strict: usize,
}

/// Work that ended and waits to be read for memories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryJob {
    pub id: i64,
    pub project: ProjectId,
    pub session: Option<SessionId>,
    pub plan: Option<PlanRef>,
    pub text: String,
    pub attempts: u32,
    pub created_at: Millis,
}

impl Store {
    /// Saves a memory. With a topic that is already saved, it becomes the next
    /// revision of that one, and stays pinned if it was.
    pub fn add_memory(
        &self,
        project: ProjectId,
        draft: &MemoryDraft,
        pinned: bool,
        by: &Provenance,
    ) -> Result<Memory> {
        self.write(|db| {
            check_project(db, project)?;
            check_folder(db, project, draft.folder)?;
            let id = save(db, project, draft, pinned, by)?;
            bump(db, project)?;
            read_one(db, id, false)
        })
    }

    /// Saves many memories in one transaction, as [`Store::add_memory`] does
    /// each. For seeding a store, such as in tests, and for large imports.
    pub fn add_memories(&self, project: ProjectId, drafts: &[MemoryDraft], by: &Provenance) -> Result<()> {
        self.write(|db| {
            check_project(db, project)?;
            for draft in drafts {
                check_folder(db, project, draft.folder)?;
                save(db, project, draft, false, by)?;
            }
            bump(db, project)
        })
    }

    /// Changes the draft of a memory: the next revision. Same as before, nothing
    /// changes. `author` is who made the change.
    pub fn edit_memory(
        &self,
        project: ProjectId,
        id: MemoryId,
        draft: &MemoryDraft,
        author: &str,
    ) -> Result<Memory> {
        self.write(|db| {
            let old = in_project(db, project, id, false)?;
            check_folder(db, project, draft.folder)?;
            if let Some(topic) = &draft.topic
                && let Some(other) = topic_holder(db, project, topic, Some(id))?
            {
                bail!("topic {topic} is already used by m{other}");
            }
            if old.draft == *draft {
                return Ok(old);
            }
            let by = Provenance { author: author.to_owned(), ..old.by.clone() };
            update(db, id, draft, old.pinned, &by, old.revision + 1, now())?;
            write_revision(db, id, old.revision + 1, draft, author, now())?;
            index(db, id, draft)?;
            let said = |draft: &MemoryDraft| (draft.title.clone(), draft.content.clone(), draft.folder);
            if said(&old.draft) != said(draft) {
                forget_files(db, id)?;
            }
            bump(db, project)?;
            read_one(db, id, false)
        })
    }

    /// Gives keywords to memories that have none, and returns those. What they
    /// say is the same: it is not a new revision, and they are not newer.
    pub fn fill_keywords(&self, project: ProjectId, keywords: &[MemoryKeywords]) -> Result<Vec<Memory>> {
        self.write(|db| {
            let mut out = vec![];
            for MemoryKeywords { memory: id, keywords } in keywords {
                let old = in_project(db, project, *id, false)?;
                if !old.draft.keywords.is_empty() || keywords.is_empty() {
                    continue;
                }
                db.execute("UPDATE memories SET keywords = ?2 WHERE id = ?1", params![id, keywords])?;
                db.execute(
                    "UPDATE memory_revisions SET keywords = ?3 WHERE memory = ?1 AND revision = ?2",
                    params![id, old.revision, keywords],
                )?;
                let new = read_one(db, *id, false)?;
                index(db, *id, &new.draft)?;
                out.push(new);
            }
            if !out.is_empty() {
                bump(db, project)?;
            }
            Ok(out)
        })
    }

    /// Pins or unpins a memory. Pinned ones start every work.
    pub fn pin_memory(&self, project: ProjectId, id: MemoryId, pinned: bool) -> Result<Memory> {
        self.write(|db| {
            in_project(db, project, id, false)?;
            db.execute("UPDATE memories SET pinned = ?2 WHERE id = ?1", params![id, pinned])?;
            bump(db, project)?;
            read_one(db, id, false)
        })
    }

    /// Takes a memory out of the lists and the index. Its history stays. It
    /// returns the memory as it was.
    pub fn remove_memory(&self, project: ProjectId, id: MemoryId) -> Result<Memory> {
        self.write(|db| {
            let old = in_project(db, project, id, false)?;
            remove(db, id)?;
            bump(db, project)?;
            Ok(old)
        })
    }

    /// The memory, if it is in the project and not removed.
    pub fn memory(&self, project: ProjectId, id: MemoryId) -> Result<Option<Memory>> {
        let conn = self.conn.lock();
        load(&conn, project, id, false)
    }

    /// Pinned first, then the last changed. Of one kind if given.
    pub fn memories(&self, project: ProjectId, kind: Option<MemoryKind>) -> Result<Vec<Memory>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {MEMORY} FROM memories m
             WHERE m.project = ?1 AND m.removed_at IS NULL AND (?2 IS NULL OR m.kind = ?2)
             ORDER BY m.pinned DESC, m.updated_at DESC, m.id DESC"
        ))?;
        collect(query.query(params![project, kind.map(kind_name)])?)
    }

    /// The last changed, first. Of one kind if given.
    pub fn recent_memories(
        &self,
        project: ProjectId,
        kind: Option<MemoryKind>,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {MEMORY} FROM memories m
             WHERE m.project = ?1 AND m.removed_at IS NULL AND (?2 IS NULL OR m.kind = ?2)
             ORDER BY m.updated_at DESC, m.id DESC LIMIT ?3"
        ))?;
        collect(query.query(params![project, kind.map(kind_name), limit_of(limit)])?)
    }

    /// Every revision of a memory and of the ones that it replaced, oldest
    /// first, the current one last.
    pub fn memory_revisions(&self, project: ProjectId, id: MemoryId) -> Result<Vec<MemoryRevision>> {
        let conn = self.conn.lock();
        in_project(&conn, project, id, true)?;
        let mut query = conn.prepare_cached(
            "WITH RECURSIVE same (id) AS (
                 SELECT ?1 UNION SELECT m.id FROM memories m JOIN same ON m.replaced_by = same.id
             )
             SELECT r.revision, r.folder, r.kind, r.title, r.content, r.topic, r.author, r.at, r.keywords,
                 nullif(r.memory, ?1)
             FROM memory_revisions r JOIN same ON same.id = r.memory
             ORDER BY r.at, r.memory = ?1, r.memory, r.revision",
        )?;
        let mut rows = query.query([id])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            out.push(MemoryRevision {
                replaced: r.get(9)?,
                revision: r.get(0)?,
                draft: MemoryDraft {
                    folder: r.get(1)?,
                    kind: parse_kind(&r.get::<_, String>(2)?)?,
                    title: r.get(3)?,
                    content: r.get(4)?,
                    topic: r.get(5)?,
                    keywords: r.get(8)?,
                },
                author: r.get(6)?,
                at: r.get(7)?,
            });
        }
        Ok(out)
    }

    /// The memories that a query finds, best first. See [`Store::search_memories`].
    pub fn find_memories(
        &self,
        project: ProjectId,
        query: &str,
        kind: Option<MemoryKind>,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        Ok(self.search_memories(project, query, kind, limit)?.memories)
    }

    /// Finds the memories by their words: all of them first; if fewer than
    /// `FILL_BELOW` match, any keyword that is not a stopword fills the rest. The
    /// query is redacted and read like the index. Title and topic weigh more
    /// than content.
    pub fn search_memories(
        &self,
        project: ProjectId,
        query: &str,
        kind: Option<MemoryKind>,
        limit: usize,
    ) -> Result<TextSearch> {
        search(&self.conn.lock(), project, &text_queries(query), kind, limit)
    }

    /// Finds the memories by the sentences of a request, each on its own. A
    /// memory is worth its best sentence, and one that matches little of all of
    /// them is not here. These are the clear ones, often none: a long sentence
    /// shares few words with what it is about.
    pub fn search_phrases(
        &self,
        project: ProjectId,
        phrases: &[Phrase],
        kind: Option<MemoryKind>,
        limit: usize,
    ) -> Result<Vec<Memory>> {
        let conn = self.conn.lock();
        let total: i64 = conn.query_row(
            "SELECT count(*) FROM memories WHERE project = ?1 AND removed_at IS NULL",
            [project],
            |r| r.get(0),
        )?;
        let total = usize::try_from(total)?;
        let mut having: HashMap<&str, HashSet<MemoryId>> = HashMap::new();
        let mut best: Vec<(Memory, f64)> = vec![];
        for phrase in phrases {
            let found = search(&conn, project, &phrase.queries, kind, PHRASE_RESULTS)?;
            if found.memories.is_empty() {
                continue;
            }
            for word in &phrase.words {
                if !having.contains_key(word.as_str()) {
                    having.insert(word, with_word(&conn, project, word)?);
                }
            }
            for memory in found.memories {
                let words = phrase.words.iter().map(|word| {
                    let ids = &having[word.as_str()];
                    (word_weight(total, ids.len()), ids.contains(&memory.id))
                });
                let Some(share) = phrase_match(words, found.strict > 0) else { continue };
                match best.iter_mut().find(|(known, _)| known.id == memory.id) {
                    Some((_, known)) => *known = known.max(share),
                    None => best.push((memory, share)),
                }
            }
        }
        best.sort_by(|(_, a), (_, b)| b.total_cmp(a));
        Ok(best.into_iter().take(limit).map(|(memory, _)| memory).collect())
    }

    /// Queues a memory for the user to approve. Nothing is saved yet. A title
    /// that is pending or saved, or a topic with the same content, is not queued
    /// again: the answer says where it is.
    pub fn propose(&self, project: ProjectId, draft: &MemoryDraft, by: &Provenance) -> Result<Proposed> {
        self.write(|db| {
            check_project(db, project)?;
            check_folder(db, project, draft.folder)?;
            if let Some(known) = known(db, project, draft, None)? {
                return Ok(Proposed::Known(known));
            }
            let id = insert_proposal(db, project, draft, by, now())?;
            bump(db, project)?;
            Ok(Proposed::New(Box::new(read_proposal(db, id)?)))
        })
    }

    /// The proposals that wait, oldest first.
    pub fn proposals(&self, project: ProjectId) -> Result<Vec<Proposal>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT {PROPOSAL} FROM memory_proposals q
             WHERE q.project = ?1 AND q.status = 'pending' ORDER BY q.at, q.id"
        ))?;
        let mut rows = query.query([project])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            out.push(read_proposal_row(r)?);
        }
        Ok(out)
    }

    /// The titles of the proposals that the user rejected, the last ones first.
    pub fn rejected_titles(&self, project: ProjectId, limit: usize) -> Result<Vec<String>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT title FROM memory_proposals WHERE project = ?1 AND status = 'rejected'
             ORDER BY closed_at DESC, id DESC LIMIT ?2",
        )?;
        let titles = query.query_map(params![project, i64::try_from(limit)?], |r| r.get(0))?;
        Ok(titles.collect::<rusqlite::Result<_>>()?)
    }

    /// The proposal, while it waits. Once approved or rejected it is not here.
    pub fn proposal(&self, project: ProjectId, id: ProposalId) -> Result<Option<Proposal>> {
        let conn = self.conn.lock();
        let found = stored_proposal(&conn, project, id)?;
        Ok(found.filter(|p| p.status == "pending").map(|p| p.proposal))
    }

    /// Changes a proposal that waits. Its title may not be the title of another
    /// one, or of a memory.
    pub fn edit_proposal(&self, project: ProjectId, id: ProposalId, draft: &MemoryDraft) -> Result<Proposal> {
        self.write(|db| {
            pending(db, project, id)?;
            check_folder(db, project, draft.folder)?;
            if let Some(other) = pending_by_key(db, project, &title_key(&draft.title), Some(id))? {
                bail!("it is already proposed as p{other}");
            }
            if let Some(saved) = saved_by_key(db, project, &title_key(&draft.title))? {
                bail!("it is already saved as m{saved}");
            }
            db.execute(
                "UPDATE memory_proposals SET folder = ?2, kind = ?3, title = ?4, title_key = ?5, content = ?6, topic = ?7,
                     keywords = ?8
                 WHERE id = ?1",
                params![
                    id,
                    draft.folder,
                    kind_name(draft.kind),
                    draft.title,
                    title_key(&draft.title),
                    draft.content,
                    draft.topic,
                    draft.keywords
                ],
            )?;
            bump(db, project)?;
            read_proposal(db, id)
        })
    }

    /// Saves the proposals as memories, all or none: a proposal that is not
    /// there, or was rejected, fails the whole call. One already approved returns
    /// its memory and saves nothing again. Empty means all that wait.
    pub fn approve(&self, project: ProjectId, ids: &[ProposalId]) -> Result<Vec<Memory>> {
        self.write(|db| {
            check_project(db, project)?;
            let ids = if ids.is_empty() { waiting_ids(db, project)? } else { ids.to_vec() };
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                let stored = stored_proposal(db, project, id)?
                    .with_context(|| format!("there is no proposal p{id} in this project"))?;
                match stored.status.as_str() {
                    "pending" => {
                        let memory = save(db, project, &stored.proposal.draft, false, &stored.proposal.by)?;
                        close_approved(db, id, memory)?;
                        bump(db, project)?;
                        out.push(read_one(db, memory, true)?);
                    }
                    "approved" => {
                        let memory = stored
                            .memory
                            .with_context(|| format!("p{id} was approved, its memory is gone"))?;
                        out.push(read_one(db, memory, true)?);
                    }
                    _ => bail!("p{id} was rejected, so it is not saved"),
                }
            }
            Ok(out)
        })
    }

    /// Saves a proposal that waits in the place of a memory, which is not found
    /// any more. What it said stays in the history of the new one, that is
    /// pinned if it was.
    pub fn approve_replacing(&self, project: ProjectId, id: ProposalId, old: MemoryId) -> Result<Memory> {
        self.write(|db| {
            pending(db, project, id)?;
            let Memory { pinned, .. } = in_project(db, project, old, false)?;
            let Proposal { draft, by, .. } = read_proposal(db, id)?;
            let new = save(db, project, &draft, pinned, &by)?;
            // With the same topic, it is already the next revision of that one.
            if new != old {
                remove(db, old)?;
                db.execute("UPDATE memories SET replaced_by = ?2 WHERE id = ?1", params![old, new])?;
            }
            close_approved(db, id, new)?;
            bump(db, project)?;
            read_one(db, new, false)
        })
    }

    /// The memory that took the place of a removed one, if one did.
    pub fn replacement(&self, project: ProjectId, id: MemoryId) -> Result<Option<MemoryId>> {
        let conn = self.conn.lock();
        let found = conn
            .query_row(
                "SELECT replaced_by FROM memories WHERE id = ?1 AND project = ?2",
                params![id, project],
                |r| r.get::<_, Option<MemoryId>>(0),
            )
            .optional()?;
        Ok(found.flatten())
    }

    /// Discards proposals that wait, with a reason. All that wait if `ids` is
    /// empty. Returns how many were rejected; one that is not waiting fails the
    /// whole call.
    pub fn reject(&self, project: ProjectId, ids: &[ProposalId], reason: &str) -> Result<usize> {
        self.write(|db| {
            check_project(db, project)?;
            let ids = if ids.is_empty() { waiting_ids(db, project)? } else { ids.to_vec() };
            for &id in &ids {
                pending(db, project, id)?;
            }
            for &id in &ids {
                let reason = (!reason.trim().is_empty()).then_some(reason);
                db.execute(
                    "UPDATE memory_proposals SET status = 'rejected', reason = ?2, closed_at = ?3 WHERE id = ?1",
                    params![id, reason, now()],
                )?;
            }
            if !ids.is_empty() {
                bump(db, project)?;
            }
            Ok(ids.len())
        })
    }

    /// The memories and waiting proposals of each project that ever had either.
    pub fn memory_counts(&self) -> Result<Vec<ProjectMemory>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT p.id,
                 (SELECT count(*) FROM memories m WHERE m.project = p.id AND m.removed_at IS NULL),
                 (SELECT count(*) FROM memory_proposals q WHERE q.project = p.id AND q.status = 'pending'),
                 COALESCE((SELECT v.changes FROM memory_versions v WHERE v.project = p.id), 0)
             FROM projects p ORDER BY p.id",
        )?;
        let mut rows = query.query([])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let (memories, pending): (i64, i64) = (r.get(1)?, r.get(2)?);
            let revision = u64::try_from(r.get::<_, i64>(3)?)?;
            // Also with nothing left: it is news for whoever saw something.
            if revision > 0 {
                out.push(ProjectMemory {
                    project: r.get(0)?,
                    memories: usize::try_from(memories)?,
                    pending: usize::try_from(pending)?,
                    revision,
                });
            }
        }
        Ok(out)
    }

    /// Queues finished work to be read for memories. With a session and `until`,
    /// the session is marked as read up to there, in the same transaction. Returns
    /// the id of the job.
    pub fn add_memory_job(
        &self,
        project: ProjectId,
        session: Option<&str>,
        plan: Option<&PlanRef>,
        text: &str,
        until: Option<&str>,
    ) -> Result<i64> {
        self.write(|db| {
            check_project(db, project)?;
            db.execute(
                "INSERT INTO memory_jobs (project, session, plan, stage, text, attempts, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                params![
                    project,
                    session,
                    plan.map(|p| &p.plan),
                    plan.and_then(|p| p.stage.as_ref()),
                    text,
                    now()
                ],
            )?;
            let id = db.last_insert_rowid();
            if let (Some(session), Some(until)) = (session, until) {
                db.execute("UPDATE sessions SET remembered_to = ?2 WHERE id = ?1", params![session, until])?;
            }
            Ok(id)
        })
    }

    /// Up to where a session was read for memories, if it was.
    pub fn remembered_until(&self, session: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        let found = conn
            .query_row("SELECT remembered_to FROM sessions WHERE id = ?1", [session], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()?;
        Ok(found.flatten())
    }

    /// Forgets every job, read or not.
    pub fn clear_memory_jobs(&self) -> Result<usize> {
        Ok(self.conn.lock().execute("DELETE FROM memory_jobs", [])?)
    }

    /// The newest events of a project whose kind starts with `prefix`, e.g. `memory.`.
    pub fn events_like(&self, project: ProjectId, prefix: &str, limit: usize) -> Result<Vec<StoredEvent>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT id, at, project, session, kind, data FROM events
             WHERE project = ?1 AND substr(kind, 1, length(?2)) = ?2 ORDER BY id DESC LIMIT ?3",
        )?;
        let mut rows = query.query(params![project, prefix, limit_of(limit)])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            out.push(StoredEvent {
                id,
                at: r.get(1)?,
                project: r.get(2)?,
                session: r.get(3)?,
                kind: r.get(4)?,
                data: serde_json::from_str(&r.get::<_, String>(5)?)
                    .with_context(|| format!("event {id} is damaged"))?,
            });
        }
        Ok(out)
    }

    /// The jobs still waiting, oldest first.
    pub fn memory_jobs(&self) -> Result<Vec<MemoryJob>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT id, project, session, plan, stage, text, attempts, created_at FROM memory_jobs ORDER BY id",
        )?;
        let mut rows = query.query([])?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            out.push(MemoryJob {
                id: r.get(0)?,
                project: r.get(1)?,
                session: r.get(2)?,
                plan: read_plan_ref(r, 3)?,
                text: r.get(5)?,
                attempts: r.get(6)?,
                created_at: r.get(7)?,
            });
        }
        Ok(out)
    }

    /// Counts one more try of a job. Returns the tries so far.
    pub fn attempt_memory_job(&self, id: i64) -> Result<u32> {
        self.write(|db| {
            let changed = db.execute("UPDATE memory_jobs SET attempts = attempts + 1 WHERE id = ?1", [id])?;
            ensure!(changed == 1, "there is no memory job {id}");
            Ok(db.query_row("SELECT attempts FROM memory_jobs WHERE id = ?1", [id], |r| r.get(0))?)
        })
    }

    /// Forgets a job, once it was read. Does nothing if it is not there.
    pub fn delete_memory_job(&self, id: i64) -> Result<()> {
        self.conn.lock().execute("DELETE FROM memory_jobs WHERE id = ?1", [id])?;
        Ok(())
    }
}

/// A proposal as it is stored, with its status.
struct Stored {
    proposal: Proposal,
    status: String,
    memory: Option<MemoryId>,
}

const PROPOSAL: &str = "q.id, q.project, q.folder, q.kind, q.title, q.content, q.topic, q.author, q.source,
    q.session, q.agent, q.plan, q.stage, q.at, q.keywords";

/// Saves a draft: the next revision of its topic if there is one, else a new memory.
fn save(
    db: &Connection,
    project: ProjectId,
    draft: &MemoryDraft,
    pinned: bool,
    by: &Provenance,
) -> Result<MemoryId> {
    let at = now();
    if let Some(topic) = &draft.topic
        && let Some(id) = topic_holder(db, project, topic, None)?
    {
        let old = read_one(db, id, false)?;
        update(db, id, draft, old.pinned || pinned, by, old.revision + 1, at)?;
        write_revision(db, id, old.revision + 1, draft, &by.author, at)?;
        index(db, id, draft)?;
        forget_files(db, id)?;
        return Ok(id);
    }
    db.execute(
        "INSERT INTO memories (project, folder, kind, title, title_key, content, topic, pinned, revision, author, source,
                               session, agent, plan, stage, created_at, updated_at, keywords)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, ?16)",
        params![
            project,
            draft.folder,
            kind_name(draft.kind),
            draft.title,
            title_key(&draft.title),
            draft.content,
            draft.topic,
            pinned,
            by.author,
            source_name(by.source),
            by.session,
            by.agent,
            by.plan.as_ref().map(|p| &p.plan),
            by.plan.as_ref().and_then(|p| p.stage.as_ref()),
            at,
            draft.keywords,
        ],
    )?;
    let id = db.last_insert_rowid();
    write_revision(db, id, 1, draft, &by.author, at)?;
    index(db, id, draft)?;
    Ok(id)
}

/// Takes a memory out of the lists and the index.
fn remove(db: &Connection, id: MemoryId) -> Result<()> {
    db.execute("UPDATE memories SET removed_at = ?2, pinned = 0 WHERE id = ?1", params![id, now()])?;
    db.execute("DELETE FROM memory_index WHERE rowid = ?1", [id])?;
    Ok(())
}

/// The proposal does not wait any more: it became this memory.
fn close_approved(db: &Connection, id: ProposalId, memory: MemoryId) -> Result<()> {
    db.execute(
        "UPDATE memory_proposals SET status = 'approved', memory = ?2, closed_at = ?3 WHERE id = ?1",
        params![id, memory, now()],
    )?;
    Ok(())
}

/// Writes the draft and provenance of a memory as its current state.
fn update(
    db: &Connection,
    id: MemoryId,
    draft: &MemoryDraft,
    pinned: bool,
    by: &Provenance,
    revision: u32,
    at: Millis,
) -> Result<()> {
    db.execute(
        "UPDATE memories SET folder = ?2, kind = ?3, title = ?4, title_key = ?5, content = ?6, topic = ?7, pinned = ?8,
             revision = ?9, author = ?10, source = ?11, session = ?12, agent = ?13, plan = ?14, stage = ?15,
             updated_at = ?16, keywords = ?17
         WHERE id = ?1",
        params![
            id,
            draft.folder,
            kind_name(draft.kind),
            draft.title,
            title_key(&draft.title),
            draft.content,
            draft.topic,
            pinned,
            revision,
            by.author,
            source_name(by.source),
            by.session,
            by.agent,
            by.plan.as_ref().map(|p| &p.plan),
            by.plan.as_ref().and_then(|p| p.stage.as_ref()),
            at,
            draft.keywords,
        ],
    )?;
    Ok(())
}

fn write_revision(
    db: &Connection,
    memory: MemoryId,
    revision: u32,
    draft: &MemoryDraft,
    author: &str,
    at: Millis,
) -> Result<()> {
    db.execute(
        "INSERT INTO memory_revisions (memory, revision, folder, kind, title, content, topic, author, at, keywords)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            memory,
            revision,
            draft.folder,
            kind_name(draft.kind),
            draft.title,
            draft.content,
            draft.topic,
            author,
            at,
            draft.keywords
        ],
    )?;
    Ok(())
}

/// Puts the words of a memory in the index, under its id.
fn index(db: &Connection, id: MemoryId, draft: &MemoryDraft) -> Result<()> {
    let topic = draft.topic.as_deref().unwrap_or_default();
    let words = index_words(&draft.title, topic, &draft.content, &draft.keywords);
    db.execute("DELETE FROM memory_index WHERE rowid = ?1", [id])?;
    db.execute(
        "INSERT INTO memory_index (rowid, title, topic, content, words) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, draft.title, topic, draft.content, words],
    )?;
    Ok(())
}

/// The reason the draft is not needed, if a memory or a proposal has it.
fn known(
    db: &Connection,
    project: ProjectId,
    draft: &MemoryDraft,
    except: Option<ProposalId>,
) -> Result<Option<String>> {
    let key = title_key(&draft.title);
    if let Some(id) = pending_by_key(db, project, &key, except)? {
        return Ok(Some(format!("it is already proposed as p{id}")));
    }
    if let Some(id) = saved_by_key(db, project, &key)? {
        return Ok(Some(format!("it is already saved as m{id}")));
    }
    if let Some(topic) = &draft.topic {
        if let Some(id) = topic_holder(db, project, topic, None)?
            && load(db, project, id, false)?.is_some_and(|m| m.draft.content == draft.content)
        {
            return Ok(Some(format!("it is already saved as m{id}")));
        }
        let same: Option<ProposalId> = db
            .query_row(
                "SELECT id FROM memory_proposals WHERE project = ?1 AND status = 'pending' AND topic = ?2
                 AND content = ?3 AND id IS NOT ?4 ORDER BY id LIMIT 1",
                params![project, topic, draft.content, except],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = same {
            return Ok(Some(format!("it is already proposed as p{id}")));
        }
    }
    Ok(None)
}

fn insert_proposal(
    db: &Connection,
    project: ProjectId,
    draft: &MemoryDraft,
    by: &Provenance,
    at: Millis,
) -> Result<ProposalId> {
    db.execute(
        "INSERT INTO memory_proposals (project, folder, kind, title, title_key, content, topic, author, source, session,
                                       agent, plan, stage, at, keywords, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 'pending')",
        params![
            project,
            draft.folder,
            kind_name(draft.kind),
            draft.title,
            title_key(&draft.title),
            draft.content,
            draft.topic,
            by.author,
            source_name(by.source),
            by.session,
            by.agent,
            by.plan.as_ref().map(|p| &p.plan),
            by.plan.as_ref().and_then(|p| p.stage.as_ref()),
            at,
            draft.keywords,
        ],
    )?;
    Ok(db.last_insert_rowid())
}

/// Fails unless the proposal is in the project and still waits.
fn pending(db: &Connection, project: ProjectId, id: ProposalId) -> Result<()> {
    let stored = stored_proposal(db, project, id)?
        .with_context(|| format!("there is no proposal p{id} in this project"))?;
    match stored.status.as_str() {
        "pending" => Ok(()),
        "approved" => match stored.memory {
            Some(memory) => bail!("p{id} is already approved as m{memory}"),
            None => bail!("p{id} is already approved"),
        },
        _ => bail!("p{id} was rejected"),
    }
}

/// The ids of the proposals that wait, oldest first.
fn waiting_ids(db: &Connection, project: ProjectId) -> Result<Vec<ProposalId>> {
    let mut query = db.prepare_cached(
        "SELECT id FROM memory_proposals WHERE project = ?1 AND status = 'pending' ORDER BY at, id",
    )?;
    let ids = query.query_map([project], |r| r.get(0))?.collect::<rusqlite::Result<Vec<ProposalId>>>()?;
    Ok(ids)
}

fn stored_proposal(db: &Connection, project: ProjectId, id: ProposalId) -> Result<Option<Stored>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT {PROPOSAL}, q.status, q.memory FROM memory_proposals q WHERE q.id = ?1 AND q.project = ?2"
    ))?;
    let mut rows = query.query(params![id, project])?;
    let Some(r) = rows.next()? else {
        return Ok(None);
    };
    Ok(Some(Stored { proposal: read_proposal_row(r)?, status: r.get(15)?, memory: r.get(16)? }))
}

fn read_proposal(db: &Connection, id: ProposalId) -> Result<Proposal> {
    let mut query =
        db.prepare_cached(&format!("SELECT {PROPOSAL} FROM memory_proposals q WHERE q.id = ?1"))?;
    let mut rows = query.query([id])?;
    let r = rows.next()?.with_context(|| format!("there is no proposal p{id}"))?;
    read_proposal_row(r)
}

fn read_proposal_row(r: &Row) -> Result<Proposal> {
    Ok(Proposal {
        id: r.get(0)?,
        project: r.get(1)?,
        draft: MemoryDraft {
            folder: r.get(2)?,
            kind: parse_kind(&r.get::<_, String>(3)?)?,
            title: r.get(4)?,
            content: r.get(5)?,
            topic: r.get(6)?,
            keywords: r.get(14)?,
        },
        by: provenance(r, 7)?,
        at: r.get(13)?,
        similar: vec![],
    })
}

fn pending_by_key(
    db: &Connection,
    project: ProjectId,
    key: &str,
    except: Option<ProposalId>,
) -> Result<Option<ProposalId>> {
    let found = db
        .query_row(
            "SELECT id FROM memory_proposals WHERE project = ?1 AND status = 'pending' AND title_key = ?2
             AND id IS NOT ?3 ORDER BY id LIMIT 1",
            params![project, key, except],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found)
}

fn saved_by_key(db: &Connection, project: ProjectId, key: &str) -> Result<Option<MemoryId>> {
    let found = db
        .query_row(
            "SELECT id FROM memories WHERE project = ?1 AND title_key = ?2 AND removed_at IS NULL ORDER BY id LIMIT 1",
            params![project, key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found)
}

/// The memory that has this topic, if it is not removed (and is not `except`).
fn topic_holder(
    db: &Connection,
    project: ProjectId,
    topic: &str,
    except: Option<MemoryId>,
) -> Result<Option<MemoryId>> {
    let found = db
        .query_row(
            "SELECT id FROM memories WHERE project = ?1 AND topic = ?2 AND removed_at IS NULL AND id IS NOT ?3",
            params![project, topic, except],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found)
}

/// The memory with this id in this project. `removed` also finds the removed ones.
fn in_project(db: &Connection, project: ProjectId, id: MemoryId, removed: bool) -> Result<Memory> {
    load(db, project, id, removed)?.with_context(|| format!("there is no memory m{id} in this project"))
}

/// A memory by id, whatever its project: only for ids that were just checked.
fn read_one(db: &Connection, id: MemoryId, removed: bool) -> Result<Memory> {
    let mut query = db.prepare_cached(&format!(
        "SELECT {MEMORY} FROM memories m WHERE m.id = ?1 AND (?2 OR m.removed_at IS NULL)"
    ))?;
    let mut rows = query.query(params![id, removed])?;
    let r = rows.next()?.with_context(|| format!("there is no memory m{id}"))?;
    read_memory(r)
}

fn load(db: &Connection, project: ProjectId, id: MemoryId, removed: bool) -> Result<Option<Memory>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT {MEMORY} FROM memories m WHERE m.id = ?1 AND m.project = ?2 AND (?3 OR m.removed_at IS NULL)"
    ))?;
    let mut rows = query.query(params![id, project, removed])?;
    rows.next()?.map(read_memory).transpose()
}

/// Fails unless the folder is in the project.
fn check_folder(db: &Connection, project: ProjectId, folder: Option<FolderId>) -> Result<()> {
    let Some(folder) = folder else {
        return Ok(());
    };
    let count: i64 = db.query_row(
        "SELECT count(*) FROM project_folders WHERE id = ?1 AND project = ?2",
        params![folder, project],
        |r| r.get(0),
    )?;
    ensure!(count == 1, "there is no folder {folder} in this project");
    Ok(())
}

fn check_project(db: &Connection, project: ProjectId) -> Result<()> {
    let count: i64 = db.query_row("SELECT count(*) FROM projects WHERE id = ?1", [project], |r| r.get(0))?;
    if count != 1 {
        bail!(no_project(project));
    }
    Ok(())
}

/// Counts a change of the project's memory.
fn bump(db: &Connection, project: ProjectId) -> Result<()> {
    db.execute(
        "INSERT INTO memory_versions (project, changes) VALUES (?1, 1)
         ON CONFLICT (project) DO UPDATE SET changes = changes + 1",
        [project],
    )?;
    Ok(())
}

/// The strict search, and the fill one if it found little.
fn search(
    db: &Connection,
    project: ProjectId,
    queries: &TextQueries,
    kind: Option<MemoryKind>,
    limit: usize,
) -> Result<TextSearch> {
    let (Some(strict), true) = (&queries.strict, limit > 0) else {
        return Ok(TextSearch::default());
    };
    let mut memories = matching(db, project, strict, kind, limit)?;
    let strict = memories.len();
    if let (true, Some(fill)) = (strict < FILL_BELOW, &queries.fill) {
        for memory in matching(db, project, fill, kind, limit)? {
            if memories.len() < limit && !memories.iter().any(|m| m.id == memory.id) {
                memories.push(memory);
            }
        }
    }
    Ok(TextSearch { memories, strict })
}

/// The memories of the project that have a word, in any of its forms.
fn with_word(db: &Connection, project: ProjectId, word: &str) -> Result<HashSet<MemoryId>> {
    let mut query = db.prepare_cached(
        "SELECT m.id FROM memory_index JOIN memories m ON m.id = memory_index.rowid
         WHERE memory_index MATCH ?1 AND m.project = ?2 AND m.removed_at IS NULL",
    )?;
    let ids = query.query_map(params![word, project], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Runs a search of the index for the project, best first.
fn matching(
    db: &Connection,
    project: ProjectId,
    expr: &str,
    kind: Option<MemoryKind>,
    limit: usize,
) -> Result<Vec<Memory>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT {MEMORY} FROM memory_index JOIN memories m ON m.id = memory_index.rowid
         WHERE memory_index MATCH ?1 AND m.project = ?2 AND m.removed_at IS NULL AND (?3 IS NULL OR m.kind = ?3)
         ORDER BY bm25(memory_index, 10.0, 6.0, 1.0, 2.0), m.updated_at DESC, m.id DESC LIMIT ?4"
    ))?;
    collect(query.query(params![expr, project, kind.map(kind_name), limit_of(limit)])?)
}

fn collect(mut rows: rusqlite::Rows<'_>) -> Result<Vec<Memory>> {
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        out.push(read_memory(r)?);
    }
    Ok(out)
}

fn read_memory(r: &Row) -> Result<Memory> {
    let id: MemoryId = r.get(0)?;
    Ok(Memory {
        id,
        project: r.get(1)?,
        draft: MemoryDraft {
            folder: r.get(2)?,
            kind: parse_kind(&r.get::<_, String>(3)?)
                .with_context(|| format!("memory m{id} has an unknown kind"))?,
            title: r.get(4)?,
            content: r.get(5)?,
            topic: r.get(6)?,
            keywords: r.get(17)?,
        },
        pinned: r.get(7)?,
        revision: r.get(8)?,
        by: provenance(r, 9)?,
        created_at: r.get(15)?,
        updated_at: r.get(16)?,
        trust: Trust::default(),
    })
}

/// The provenance in the columns author, source, session, agent, plan, stage
/// starting at `first`.
fn provenance(r: &Row, first: usize) -> Result<Provenance> {
    let source: String = r.get(first + 1)?;
    Ok(Provenance {
        author: r.get(first)?,
        source: source_of(&source)?,
        session: r.get(first + 2)?,
        agent: r.get(first + 3)?,
        plan: read_plan_ref(r, first + 4)?,
    })
}

fn source_name(source: MemorySource) -> &'static str {
    match source {
        MemorySource::User => "user",
        MemorySource::Proposal => "proposal",
        MemorySource::Extraction => "extraction",
        MemorySource::Scan => "scan",
    }
}

fn source_of(name: &str) -> Result<MemorySource> {
    Ok(match name {
        "user" => MemorySource::User,
        "proposal" => MemorySource::Proposal,
        "extraction" => MemorySource::Extraction,
        "scan" => MemorySource::Scan,
        other => bail!("unknown memory source: {other}"),
    })
}

/// A limit as SQLite takes it.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests;
