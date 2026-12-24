//! Finding what is relevant: by the words first, and by asking a model if they
//! say little. And telling it to whoever starts.

use std::collections::BTreeSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_agents::{CLAUDE, Question, ask};
use bc_domain::memory::{
    AUTO_TIMEOUT, CACHE_TTL, CANDIDATE_MAX, CONTEXT_RESULTS, KEYWORDS_TIMEOUT, Mode, WEAK_BELOW, choose_mode,
    context_items, fit_keywords, is_weak, lines, merged, parse_keywords, parse_numbered, parse_picks,
    permutation, phrases,
};
use bc_domain::redact::redact;
use bc_proto::{
    Agent, Found, KEYWORDS_BATCH, Memory, MemoryId, MemoryKeywords, MemoryKind, PlanRef, Project, ProjectId,
    SearchMethod, Stage, Usage,
};
use bc_store::{MemoryUse, TextSearch};
use parking_lot::Mutex;
use serde_json::json;

use super::is_internal;
use crate::core::State;
use crate::flow::next_task;
use crate::{Core, log};

/// The model that chooses, if the one of the settings is of another backend.
const MODEL: &str = "haiku";
/// Of what an agent is asked, the start says what it is about.
const QUERY: usize = 1000;
const MAX_ANSWERS: usize = 256;

/// What to look for.
pub(crate) struct Recall<'a> {
    pub project: ProjectId,
    /// The last ones if it is empty.
    pub query: &'a str,
    pub kind: Option<MemoryKind>,
    pub limit: usize,
    pub model: Model,
    /// For the log.
    pub who: &'a str,
}

/// Whether a model helps, if the settings let it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Model {
    No,
    /// Only with what it said already, because somebody waits for this.
    Known,
    /// All of the search can take this long.
    Within(Duration),
}

/// What the model answered, while it is worth something.
#[derive(Default)]
pub(crate) struct Answers(Mutex<Vec<(Key, Instant, Vec<i64>)>>);

#[derive(PartialEq)]
struct Key {
    project: ProjectId,
    revision: u64,
    query: String,
    kind: Option<MemoryKind>,
    limit: usize,
}

impl Answers {
    fn get(&self, key: &Key) -> Option<Vec<i64>> {
        let all = self.0.lock();
        let (_, _, ids) = all.iter().find(|(known, at, _)| known == key && at.elapsed() < CACHE_TTL)?;
        Some(ids.clone())
    }

    fn put(&self, key: Key, ids: Vec<i64>) {
        let mut all = self.0.lock();
        // The ones of an older revision are of no use any more.
        all.retain(|(old, at, _)| {
            at.elapsed() < CACHE_TTL
                && (old.project != key.project || old.revision == key.revision)
                && *old != key
        });
        if all.len() >= MAX_ANSWERS {
            all.remove(0);
        }
        all.push((key, Instant::now(), ids));
    }
}

impl Core {
    pub(crate) fn recall(&self, wanted: &Recall) -> Result<Found> {
        let started = Instant::now();
        let &Recall { project, kind, limit, .. } = wanted;
        // Before anything sees it: the index, the model or the log.
        let query = redact(wanted.query.trim());
        if query.is_empty() {
            let memories = self.store.recent_memories(project, kind, limit)?;
            return Ok(Found { memories, method: SearchMethod::Recent, note: None });
        }
        let TextSearch { memories, strict } =
            self.store.search_memories(project, &query, kind, limit.max(WEAK_BELOW))?;
        // In a long request, what one of its sentences finds goes first. The
        // words of all of it find something of everything, so the model looks.
        let phrases = phrases(&query);
        let is_long = phrases.len() > 1;
        let clear = match is_long {
            true => self.store.search_phrases(project, &phrases, kind, limit)?,
            false => vec![],
        };
        let wants_model = if is_long { clear.len() < limit } else { is_weak(strict) };
        let memories = merged(clear.clone(), memories, limit);
        let mut found = Found { memories, method: SearchMethod::Text, note: None };
        let mut usage = Usage::default();
        let settings = self.memory_settings();
        if wants_model && wanted.model != Model::No && settings.enabled && settings.model_search {
            let until = match wanted.model {
                Model::Within(timeout) => Some(started + timeout),
                Model::No | Model::Known => None,
            };
            // Something may be better than nothing, so what the words found
            // stays if the model can't say.
            match self.pick(wanted, &query, until, &mut usage) {
                Ok(Some(picked)) => {
                    let memories = merged(clear, picked, limit);
                    found = Found { memories, method: SearchMethod::Model, note: None };
                }
                Ok(None) => {}
                Err(e) => found.note = Some(redact(&format!("{e:#}"))),
            }
        }
        let more = json!({
            "count": found.memories.len(),
            "method": found.method,
            "note": found.note,
            "cost": usage.cost,
            "millis": started.elapsed().as_millis() as u64,
        });
        self.memory_noted(project, "recalled", wanted.who, &crate::live::clip(&query, 200), more);
        Ok(found)
    }

    /// The ones that a model says that are relevant, which can be none. `None`
    /// if there is nothing to choose from, or it was not asked: without `until`,
    /// only what it answered before counts.
    fn pick(
        &self,
        &Recall { project, kind, limit, .. }: &Recall,
        query: &str,
        until: Option<Instant>,
        usage: &mut Usage,
    ) -> Result<Option<Vec<Memory>>> {
        let all = self.store.memories(project, kind)?;
        if all.is_empty() {
            return Ok(None);
        }
        let revision = self.state().snapshot.memory(project).map_or(0, |memory| memory.revision);
        let key = Key { project, revision, query: query.to_owned(), kind, limit };
        if let Some(ids) = self.answers.get(&key) {
            let known = ids.iter().filter_map(|id| all.iter().find(|memory| memory.id == *id));
            return Ok(Some(known.cloned().collect()));
        }
        let Some(until) = until else { return Ok(None) };
        let mode = choose_mode(&all);
        let all = match mode {
            Mode::Candidates => self.candidates(project, kind, query, until, usage)?,
            Mode::Full | Mode::Index => all,
        };
        // Models prefer what comes first. The same query has the same order.
        let mut seed = DefaultHasher::new();
        query.hash(&mut seed);
        let order = permutation(all.len(), seed.finish());
        let shown: Vec<Memory> = order.into_iter().map(|i| all[i].clone()).collect();
        let prompts = self.prompts();
        let memories = lines(mode, &shown).join("\n");
        let system = prompts.render("memory.pick", &[("max", &limit.to_string())])?;
        let text = prompts.render("memory.pick_user", &[("query", query), ("memories", &memories)])?;
        let answer = self.ask_model(project, &system, &text, until, usage)?;
        let picked: Vec<Memory> =
            parse_picks(&answer, shown.len(), limit)?.into_iter().map(|i| shown[i].clone()).collect();
        self.answers.put(key, picked.iter().map(|memory| memory.id).collect());
        Ok(Some(picked))
    }

    /// Of a project with more than a model can read, the ones that could be
    /// about it, in any language.
    fn candidates(
        &self,
        project: ProjectId,
        kind: Option<MemoryKind>,
        query: &str,
        until: Instant,
        usage: &mut Usage,
    ) -> Result<Vec<Memory>> {
        let system = self.prompts().render("memory.rewrite", &[])?;
        let keywords = parse_keywords(&self.ask_model(project, &system, query, until, usage)?)?;
        // Both lists take turns, so that the words of the question cannot crowd
        // out what the keywords found.
        let lists = [query, &keywords.join(" ")]
            .map(|text| self.store.find_memories(project, text, kind, CANDIDATE_MAX));
        let [words, keys] = lists;
        let (words, keys) = (words?, keys?);
        let mut found: Vec<Memory> = vec![];
        for i in 0..CANDIDATE_MAX {
            for memory in [words.get(i), keys.get(i)].into_iter().flatten() {
                if found.len() < CANDIDATE_MAX && !found.iter().any(|known| known.id == memory.id) {
                    found.push(memory.clone());
                }
            }
        }
        Ok(found)
    }

    /// What a model would search these memories with.
    pub(super) fn suggest_keywords(
        &self,
        project: ProjectId,
        ids: &[MemoryId],
    ) -> Result<Vec<MemoryKeywords>> {
        ensure!(ids.len() <= KEYWORDS_BATCH, "at most {KEYWORDS_BATCH} memories at once");
        let memories = ids.iter().map(|id| self.existing_memory(project, *id)).collect::<Result<Vec<_>>>()?;
        if memories.is_empty() {
            return Ok(vec![]);
        }
        let system = self.prompts().render("memory.keywords", &[])?;
        let text = lines(Mode::Full, &memories).join("\n");
        let until = Instant::now() + KEYWORDS_TIMEOUT;
        let answer = self.ask_model(project, &system, &text, until, &mut Usage::default())?;
        let words = parse_numbered(&answer, memories.len())?.into_iter();
        Ok(words
            .map(|(i, words)| MemoryKeywords { memory: memories[i].id, keywords: fit_keywords(&words) })
            .collect())
    }

    fn ask_model(
        &self,
        project: ProjectId,
        system: &str,
        text: &str,
        until: Instant,
        usage: &mut Usage,
    ) -> Result<String> {
        let settings = self.memory_settings();
        let model = if settings.backend == CLAUDE { &*settings.model } else { MODEL };
        let timeout = until.saturating_duration_since(Instant::now());
        if timeout < Duration::from_millis(100) {
            bail!("it took too long");
        }
        // A directory of its own: the instructions of a project would only
        // cost more.
        let cwd = tempfile::tempdir().context("a directory for the model")?;
        let env = self.agent_env();
        let asked = ask(&Question {
            command: &self.config.claude,
            env: &env,
            cwd: cwd.path(),
            model,
            system,
            text,
            timeout,
        });
        if !asked.usage.is_empty() {
            self.record_recall(project, CLAUDE, model, asked.usage);
            *usage = *usage + asked.usage;
        }
        asked.answer
    }

    /// What somebody that starts with this work has to know, or nothing. It is
    /// not counted as a use: who gives it to somebody does.
    pub(crate) fn memory_block(&self, project: &Project, query: &str, who: &str, model: Model) -> String {
        self.new_memories(project, query, who, model, &BTreeSet::new()).0
    }

    /// The same without the ones that it knows, and which ones they are.
    fn new_memories(
        &self,
        project: &Project,
        query: &str,
        who: &str,
        model: Model,
        known: &BTreeSet<i64>,
    ) -> (String, Vec<i64>) {
        let block = || -> Result<(String, Vec<i64>)> {
            if !self.memory_settings().enabled {
                return Ok(Default::default());
            }
            let mut memories = self.store.memories(project.id, None)?;
            memories.retain(|memory| memory.pinned);
            let wanted =
                Recall { project: project.id, query, kind: None, limit: CONTEXT_RESULTS, model, who };
            memories.extend(self.recall(&wanted)?.memories);
            memories.retain(|memory| !known.contains(&memory.id));
            let alias = |id| project.folders.iter().find(|folder| folder.id == id).map(|f| f.alias.clone());
            let is_stale =
                |memory: &Memory| self.changed_files(project, memory.id).is_ok_and(|files| !files.is_empty());
            let items = context_items(&memories, alias, is_stale);
            if items.ids.is_empty() {
                return Ok(Default::default());
            }
            let count = items.ids.len().to_string();
            let text =
                self.prompts().render("memory.context", &[("items", &items.text), ("count", &count)])?;
            Ok((text, items.ids))
        };
        block().unwrap_or_else(|e| {
            log!("the memory of {}: {e:#}", project.name);
            Default::default()
        })
    }

    /// The same for an agent.
    pub(crate) fn agent_memory(&self, agent: &Agent, brief: &str) -> String {
        // They get what there is in another way.
        if is_internal(&agent.role) {
            return String::new();
        }
        let Ok(project) = self.store.project(agent.project) else { return String::new() };
        // The brief of a stage says more than what it is about.
        let stage = agent.plan.as_ref().and_then(|of| stage_request(&self.state(), of));
        let about = stage.unwrap_or_else(|| match brief.trim_start().starts_with(&agent.title) {
            true => brief.to_owned(),
            false => format!("{}\n{brief}", agent.title),
        });
        let model = Model::Within(AUTO_TIMEOUT);
        let (text, ids) =
            self.new_memories(&project, &start_of(&about), &agent.role, model, &BTreeSet::new());
        self.used(&ids, MemoryUse::Shown);
        text
    }

    /// Asks the model about a task that a session is about to get, so that
    /// [`Core::session_memory`] has its answer. What it returns ends when the
    /// search does. `None` if no model would be asked.
    pub(crate) fn search_ahead(self: &Arc<Self>, session: &str, task: &str) -> Option<Receiver<()>> {
        let settings = self.memory_settings();
        if !settings.enabled || !settings.model_search {
            return None;
        }
        let (project, label) = {
            let state = self.state();
            let found = state.snapshot.session(session)?;
            (found.project, redact(found.label()))
        };
        let (over, searched) = channel();
        let query = start_of(task);
        self.spawn(session, move |core, _| {
            let _over = over;
            let model = Model::Within(AUTO_TIMEOUT);
            let wanted =
                Recall { project, query: &query, kind: None, limit: CONTEXT_RESULTS, model, who: &label };
            if let Err(e) = core.recall(&wanted) {
                log!("the memories for a task: {e:#}");
            }
        });
        Some(searched)
    }

    /// The same for a session about its work, without what its conversation was
    /// already given. Claude Code waits for it: no model is asked, but what
    /// [`Core::search_ahead`] brought is there.
    pub(crate) fn session_memory(&self, session: &str, work: &str) -> String {
        let (project, label, run, known) = {
            let state = self.state();
            let Some(found) = state.snapshot.session(session) else { return String::new() };
            let Some(process) = state.processes.get(session) else { return String::new() };
            (found.project, found.label().to_owned(), process.run, process.remembered.clone())
        };
        let Ok(project) = self.store.project(project) else { return String::new() };
        let (text, ids) = self.new_memories(&project, &start_of(work), &redact(&label), Model::Known, &known);
        self.used(&ids, MemoryUse::Shown);
        if let Some(process) = self.state().processes.get_mut(session).filter(|p| p.run == run) {
            process.remembered.extend(ids);
        }
        text
    }
}

/// What it is about, of a text that can be very long.
fn start_of(work: &str) -> String {
    work.chars().take(QUERY).collect()
}

/// What a session that starts a conversation has to do: nothing if it is not
/// known. `None` if it is about to be told.
pub(crate) fn starting_work(state: &State, session: &str) -> Option<String> {
    let of = state.snapshot.session(session).and_then(|found| found.plan.as_ref());
    if let Some(request) = of.and_then(|of| stage_request(state, of)) {
        return Some(request);
    }
    match state.flows.get(session) {
        // Its task is over. The next one comes with its own memories.
        Some(flow) if flow.flow().stage == Stage::Clearing => {
            let next = state.config(flow).is_ok_and(|config| config.next)
                && next_task(state, flow.flow().project, session).is_some();
            (!next).then(String::new)
        }
        _ => {
            Some(state.snapshot.session_flow(session).and_then(|flow| flow.task.clone()).unwrap_or_default())
        }
    }
}

/// What the plan asks of a stage.
fn stage_request(state: &State, of: &PlanRef) -> Option<String> {
    let stage = state.snapshot.plan(&of.plan)?.spec.stage(of.stage.as_deref()?)?;
    Some(format!("{}\n{}", stage.title, stage.prompt))
}
