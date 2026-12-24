//! What each project remembers: who can change it, and what is told about it.
//!
//! It helps the work, and it is never in its way: whatever goes wrong here is
//! logged, and the work goes on without it.

mod extract;
mod recall;
mod trust;

use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use bc_domain::memory::{EXPLICIT_TIMEOUT, apply, clean_draft, fit_keywords};
use bc_domain::redact::redact;
use bc_proto::{
    Change, Memory, MemoryAction, MemoryEvent, MemorySettings, MemorySource, Origin, ProjectId,
    ProjectMemory, Proposed, Provenance, Reply,
};
use bc_store::{MemoryUse, StoredEvent};
use serde_json::{Value, json};

use crate::notes::Caller;
use crate::{Core, claude, log};

pub(crate) use extract::Extractions;
pub(crate) use recall::{Answers, Model, Recall, starting_work};

/// What this module says in the activity log starts with this.
const LOG: &str = "memory.";
/// Memories that a search returns if nobody says how many.
const RESULTS: usize = 5;
const MAX_RESULTS: usize = 50;
const MAX_LOG: usize = 1000;

const OFF: &str = "the memory is off: the user turns it on with `bcode memory enable` or in the settings";

/// The roles that work for the memory itself.
pub(crate) const EXTRACTOR: &str = "memory";
const SCANNER: &str = "memory-scan";

/// Whether it works for the memory, and not for the user.
fn is_internal(role: &str) -> bool {
    role == EXTRACTOR || role == SCANNER
}

impl Core {
    pub(crate) fn memory(self: &Arc<Self>, origin: &Origin, action: MemoryAction) -> Result<Reply> {
        let caller = self.caller(origin)?;
        let project = caller.project;
        let user_only = match &action {
            MemoryAction::Search { .. }
            | MemoryAction::Get { .. }
            | MemoryAction::List { .. }
            | MemoryAction::History { .. }
            | MemoryAction::Propose { .. }
            | MemoryAction::Pending
            | MemoryAction::Context { .. }
            | MemoryAction::Log { .. } => false,
            MemoryAction::Add { .. }
            | MemoryAction::Edit { .. }
            | MemoryAction::Pin { .. }
            | MemoryAction::Confirm { .. }
            | MemoryAction::Remove { .. }
            | MemoryAction::EditProposal { .. }
            | MemoryAction::Approve { .. }
            | MemoryAction::Reject { .. }
            | MemoryAction::SuggestKeywords { .. }
            | MemoryAction::FillKeywords { .. }
            | MemoryAction::Scan { .. } => true,
        };
        if user_only {
            self.only_user(origin).context(
                "nothing is saved without the user: propose it with `bcode memory propose`, and they decide",
            )?;
        }
        let who = author(&caller);
        let saved = |what: &str, memory: Memory| {
            self.memory_did(project, what, &who, &memory.draft.title, json!({"id": memory.id}));
            Ok(Reply::Memory(Box::new(memory)))
        };
        match action {
            MemoryAction::Search { query, kind, limit, text_only } => {
                let limit = limit.unwrap_or(RESULTS).clamp(1, MAX_RESULTS);
                // The one that looks for memories would ask about its own work.
                let own = caller.agent.as_ref().is_some_and(|agent| agent.role == EXTRACTOR);
                let model = if text_only || own { Model::No } else { Model::Within(EXPLICIT_TIMEOUT) };
                let mut found =
                    self.recall(&Recall { project, query: &query, kind, limit, model, who: &who })?;
                self.with_trust(project, &mut found.memories)?;
                // What the user looks for says nothing about whether it helps.
                let helps = match &caller.agent {
                    Some(agent) => !is_internal(&agent.role),
                    None => caller.session.is_some(),
                };
                if helps {
                    let ids: Vec<_> = found.memories.iter().map(|memory| memory.id).collect();
                    self.used(&ids, MemoryUse::Shown);
                }
                Ok(Reply::Found(found))
            }
            MemoryAction::Get { memory } => {
                let mut found = [self.existing_memory(project, memory)?];
                self.with_trust(project, &mut found)?;
                let [found] = found;
                self.used(&[memory], MemoryUse::Opened);
                Ok(Reply::Memory(Box::new(found)))
            }
            MemoryAction::List { kind } => {
                let mut memories = self.store.memories(project, kind)?;
                self.with_trust(project, &mut memories)?;
                Ok(Reply::Memories(memories))
            }
            MemoryAction::History { memory } => {
                self.existing_memory(project, memory)?;
                Ok(Reply::Revisions(self.store.memory_revisions(project, memory)?))
            }
            MemoryAction::Add { draft, pinned } => {
                let by = Provenance { source: MemorySource::User, ..provenance(&caller) };
                let memory = self.store.add_memory(project, &clean_draft(draft)?, pinned, &by)?;
                self.note_files(Some(project));
                saved("saved", memory)
            }
            MemoryAction::Edit { memory, edit } => {
                let old = self.existing_memory(project, memory)?;
                let new = self.store.edit_memory(project, memory, &apply(&old.draft, &edit)?, &who)?;
                self.note_files(Some(project));
                saved("changed", new)
            }
            MemoryAction::Pin { memory, pinned } => {
                let what = if pinned { "pinned" } else { "unpinned" };
                saved(what, self.store.pin_memory(project, memory, pinned)?)
            }
            MemoryAction::Confirm { memory } => {
                let memory = self.existing_memory(project, memory)?;
                self.confirm(&memory)?;
                saved("confirmed", memory)
            }
            MemoryAction::Remove { memory } => {
                saved("removed", self.store.remove_memory(project, memory)?)?;
                Ok(Reply::Ok)
            }
            MemoryAction::Propose { draft } => {
                ensure!(self.memory_settings().enabled, OFF);
                let proposed = self.store.propose(project, &clean_draft(draft)?, &provenance(&caller))?;
                if let Proposed::New(proposal) = &proposed {
                    let more = json!({"id": proposal.id});
                    self.memory_did(project, "proposed", &who, &proposal.draft.title, more);
                }
                Ok(Reply::Proposed(proposed))
            }
            MemoryAction::Pending => {
                let proposals = self.store.proposals(project)?;
                Ok(Reply::Proposals(self.with_similar(project, proposals)?))
            }
            MemoryAction::EditProposal { proposal, edit } => {
                let old = self.store.proposals(project)?.into_iter().find(|p| p.id == proposal);
                let old = old.with_context(|| format!("the proposal p{proposal} does not wait any more"))?;
                let new = self.store.edit_proposal(project, proposal, &apply(&old.draft, &edit)?)?;
                self.memory_changed(project);
                Ok(Reply::Proposals(self.with_similar(project, vec![new])?))
            }
            MemoryAction::Approve { proposals, replace } => {
                let memories = match (replace, &*proposals) {
                    (None, _) => self.store.approve(project, &proposals)?,
                    (Some(old), [proposal]) => {
                        self.existing_memory(project, old)?;
                        vec![self.store.approve_replacing(project, *proposal, old)?]
                    }
                    (Some(_), _) => bail!("only one proposal can take the place of a memory"),
                };
                self.note_files(Some(project));
                for memory in &memories {
                    let more = json!({"id": memory.id, "replaced": replace});
                    self.memory_did(project, "approved", &who, &memory.draft.title, more);
                }
                Ok(Reply::Memories(memories))
            }
            MemoryAction::Reject { proposals, reason } => {
                let reason = redact(reason.trim());
                let count = self.store.reject(project, &proposals, &reason)?;
                self.memory_did(project, "rejected", &who, &reason, json!({"count": count}));
                Ok(Reply::Ok)
            }
            MemoryAction::Context { query } => {
                let project = self.store.project(project)?;
                Ok(Reply::Text(self.memory_block(&project, &query, &who, Model::Within(EXPLICIT_TIMEOUT))))
            }
            MemoryAction::SuggestKeywords { memories } => {
                ensure!(self.memory_settings().enabled, OFF);
                Ok(Reply::Keywords(self.suggest_keywords(project, &memories)?))
            }
            MemoryAction::FillKeywords { mut keywords } => {
                for one in &mut keywords {
                    one.keywords = fit_keywords(&one.keywords);
                }
                let memories = self.store.fill_keywords(project, &keywords)?;
                if !memories.is_empty() {
                    let more = json!({"count": memories.len()});
                    self.memory_did(project, "keywords", &who, "", more);
                }
                Ok(Reply::Memories(memories))
            }
            MemoryAction::Log { limit } => {
                let events = self.store.events_like(project, LOG, limit.min(MAX_LOG))?;
                Ok(Reply::MemoryLog(events.into_iter().map(event).collect()))
            }
            MemoryAction::Scan { focus, choice } => {
                Ok(Reply::Agent(Box::new(self.scan(project, &focus, choice)?)))
            }
        }
    }

    pub(crate) fn memory_settings(&self) -> MemorySettings {
        self.state().snapshot.settings.memory.clone()
    }

    /// After the settings changed, or when the core starts.
    pub(crate) fn follow_memory_settings(self: &Arc<Self>) {
        let settings = self.memory_settings();
        if let Err(e) = claude::write_plugin(&self.config.home, settings.enabled) {
            log!("writing the plugin of the sessions: {e}");
        }
        if settings.enabled && settings.extract {
            self.run_extractions();
        } else if let Err(e) = self.store.clear_memory_jobs() {
            // What ended meanwhile is not looked at later: the user said no.
            log!("forgetting the work that ended: {e:#}");
        }
    }

    fn existing_memory(&self, project: ProjectId, id: i64) -> Result<Memory> {
        if let Some(memory) = self.store.memory(project, id)? {
            return Ok(memory);
        }
        match self.store.replacement(project, id)? {
            Some(new) => bail!("m{new} took the place of m{id}: see its history"),
            None => bail!("there is no memory m{id} in this project"),
        }
    }

    /// Tells the clients, and the activity log. `more` has what else is known.
    fn memory_did(&self, project: ProjectId, what: &str, who: &str, text: &str, more: Value) {
        self.memory_noted(project, what, who, text, more);
        self.memory_changed(project);
    }

    /// The same for what changes nothing.
    fn memory_noted(&self, project: ProjectId, what: &str, who: &str, text: &str, more: Value) {
        let mut data = json!({"who": who, "text": text});
        if let (Some(data), Value::Object(more)) = (data.as_object_mut(), more) {
            data.extend(more);
        }
        self.record(project, None, &format!("{LOG}{what}"), data);
    }

    fn memory_changed(&self, project: ProjectId) {
        let mut state = self.state();
        match self.store.memory_counts() {
            Ok(counts) => {
                let count = counts.into_iter().find(|count| count.project == project).unwrap_or_default();
                self.publish(&mut state, Change::Memory(ProjectMemory { project, ..count }));
            }
            Err(e) => log!("counting the memories: {e:#}"),
        }
    }
}

fn author(caller: &Caller) -> String {
    match (&caller.agent, &caller.session) {
        (Some(agent), _) => format!("{} ({})", agent.role, agent.backend),
        (None, Some(session)) => redact(session.label()),
        (None, None) => "you".to_owned(),
    }
}

fn provenance(caller: &Caller) -> Provenance {
    let source = match caller.agent.as_ref().map(|agent| &*agent.role) {
        Some(EXTRACTOR) => MemorySource::Extraction,
        Some(SCANNER) => MemorySource::Scan,
        _ => MemorySource::Proposal,
    };
    let known = caller.agent.is_some() || caller.session.is_some();
    Provenance {
        author: author(caller),
        source,
        session: caller.session.as_ref().map(|session| session.id.clone()),
        agent: caller.agent.as_ref().map(|agent| agent.id.clone()),
        plan: caller.plan.clone().filter(|_| known),
    }
}

fn event(StoredEvent { at, kind, data, .. }: StoredEvent) -> MemoryEvent {
    let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
    let known = |key: &str| data.get(key).cloned().filter(|value| !value.is_null());
    MemoryEvent {
        at,
        what: kind.trim_start_matches(LOG).to_owned(),
        who: text("who"),
        text: text("text"),
        count: known("count").and_then(|n| serde_json::from_value(n).ok()),
        method: known("method").and_then(|method| serde_json::from_value(method).ok()),
        note: known("note").and_then(|note| note.as_str().map(str::to_owned)),
        cost: known("cost").and_then(|cost| serde_json::from_value(cost).ok()),
        millis: known("millis").and_then(|n| n.as_u64()),
    }
}
