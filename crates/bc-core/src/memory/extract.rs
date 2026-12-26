//! Agents that look for memories: in work that ended, on their own, and in the
//! files of a project, when the user asks. They only propose.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use bc_agents::Role;
use bc_domain::memory::{
    EXTRACT_CONCURRENCY, EXTRACT_MAX, EXTRACT_TIMEOUT, SCAN_MAX, transcript_tail, worth_extracting,
};
use bc_domain::redact::redact;
use bc_proto::{Agent, AgentChoice, AgentStatus, PlanRef, Project, ProjectId, SessionKind, What};
use bc_store::MemoryJob;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::{EXTRACTOR, OFF, SCANNER, is_internal};
use crate::agents::NewAgent;
use crate::live::clip;
use crate::{Core, log};

/// Reading a big project takes a while.
const SCAN_TIMEOUT: Duration = Duration::from_secs(45 * 60);
/// Of a conversation, the end is what is read.
const TRANSCRIPT_MAX: u64 = 4 << 20;
/// Work that nobody could look at in this many times is let go: it may be what
/// stops the core.
const ATTEMPTS: u32 = 2;
/// Of what an agent was asked, how many characters are read.
const BRIEF_MAX: usize = 2000;
/// How much of a transcript is read at once.
const ENTRIES_MAX: usize = 1 << 20;
/// Characters of the titles that an agent is told not to repeat.
const EXISTING_MAX: usize = 8000;
/// Characters of the instructions of a project that it is told not to repeat.
const RULES_MAX: usize = 32_000;
/// The rejected titles that it is told, the last ones.
const REJECTED_MAX: usize = 60;
/// Where a project keeps the instructions that agents already get.
const RULES: [&str; 3] = ["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md"];
/// What these say is about the change at hand, and whoever made the change is
/// told, so it is in the work that is looked at when that ends. The answers of
/// the last one are messages of commits, which are in git.
const NOT_LOOKED_AT: [&str; 3] = ["review", "tests", "commit"];

/// The jobs that somebody is looking at.
#[derive(Default)]
pub(crate) struct Extractions(Mutex<BTreeSet<i64>>);

/// What was said in a conversation after a moment.
#[derive(Debug, Default, PartialEq)]
struct Talk {
    text: String,
    /// The time of the last thing, as it is written there.
    until: Option<String>,
}

impl Core {
    fn extracts(&self) -> bool {
        let settings = self.memory_settings();
        settings.enabled && settings.extract
    }

    /// Looks at the work of an agent. Before it is over for everybody else: if
    /// the core dies in between, it is not lost.
    pub(crate) fn remember_agent(self: &Arc<Self>, agent: &Agent, brief: &str, answer: &str) {
        if is_internal(&agent.role) || NOT_LOOKED_AT.contains(&&*agent.role) || !self.extracts() {
            return;
        }
        let text = match self.work_of(agent, brief, answer) {
            Ok(text) if worth_extracting(&text) => text,
            Ok(_) => return,
            Err(e) => return log!("the work of agent {}: {e:#}", agent.id),
        };
        let session = agent.session.as_deref();
        match self.store.add_memory_job(agent.project, session, agent.plan.as_ref(), &text, None) {
            Ok(_) => self.run_extractions(),
            Err(e) => log!("the work of agent {}: {e:#}", agent.id),
        }
    }

    /// What an agent was asked, said and did, without what its tools answered.
    /// Answers are short: alone, they seldom have the why. The `brief` is what
    /// somebody wrote: the one in the transcript has also what we add.
    fn work_of(&self, agent: &Agent, brief: &str, answer: &str) -> Result<String> {
        let mut work = vec![];
        let mut seq = 0;
        loop {
            let entries = self.store.entries(&agent.id, seq, ENTRIES_MAX)?;
            if entries.is_empty() {
                break;
            }
            seq += entries.len() as u64;
            for entry in entries {
                match entry.what {
                    What::Text { text } => work.push(format!("AGENT: {}", text.trim())),
                    What::Tool { name, summary, .. } => work.push(format!("TOOL: {name}: {summary}")),
                    _ => {}
                }
            }
        }
        // Most of them say it also while they work.
        let answer = format!("AGENT: {}", redact(answer.trim()));
        if work.last() != Some(&answer) {
            work.push(answer);
        }
        let brief: String = redact(brief.trim()).chars().take(BRIEF_MAX).collect();
        Ok(format!("TASK: {brief}\n\n{}", transcript_tail(&work.join("\n\n"))))
    }

    /// Looks at what was said in a session since the last time. On a thread of
    /// its own. `path` is where the conversation is, if it is not the one that
    /// the session has now.
    pub(crate) fn remember_session(self: &Arc<Self>, id: &str, path: Option<PathBuf>) {
        if !self.extracts() {
            return;
        }
        let Some(session) = self.state().snapshot.session(id).cloned() else { return };
        if session.kind != SessionKind::Claude {
            return;
        }
        let core = Arc::clone(self);
        let work = move || -> Result<()> {
            let path = path.or_else(|| conversation(&core.config.claude_dir, session.claude_id.as_deref()?));
            let Some(path) = path else { return Ok(()) };
            // One at a time: two would read the same.
            let _reading = core.remembering.lock();
            let after = core.store.remembered_until(&session.id)?;
            let talk = read_talk(&path, after.as_deref())?;
            if !worth_extracting(&talk.text) {
                return Ok(());
            }
            let text = transcript_tail(&talk.text);
            let until = talk.until.as_deref();
            core.store.add_memory_job(
                session.project,
                Some(&session.id),
                session.plan.as_ref(),
                &text,
                until,
            )?;
            core.run_extractions();
            Ok(())
        };
        let id = id.to_owned();
        let spawned = thread::Builder::new().name(format!("remember-{id}")).spawn(move || {
            if let Err(e) = work() {
                log!("the conversation of {id}: {e:#}");
            }
        });
        if let Err(e) = spawned {
            log!("cannot start a thread: {e}");
        }
    }

    /// Starts an agent for each job that waits, as many as can work at once.
    pub(crate) fn run_extractions(self: &Arc<Self>) {
        while self.extracts() && !self.state().closing {
            let next = || -> Result<Option<MemoryJob>> {
                let mut running = self.extractions.0.lock();
                if running.len() >= EXTRACT_CONCURRENCY {
                    return Ok(None);
                }
                let job = self.store.memory_jobs()?.into_iter().find(|job| !running.contains(&job.id));
                if let Some(job) = &job {
                    running.insert(job.id);
                }
                Ok(job)
            };
            let job = match next() {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(e) => return log!("the work that ended: {e:#}"),
            };
            if let Err(e) = self.extract(&job) {
                // It would fail again.
                self.memory_noted(
                    job.project,
                    "extracting",
                    EXTRACTOR,
                    "",
                    json!({"note": format!("{e:#}")}),
                );
                if !self.state().closing {
                    self.forget_job(job.id);
                }
                self.extractions.0.lock().remove(&job.id);
            }
        }
    }

    fn extract(self: &Arc<Self>, job: &MemoryJob) -> Result<()> {
        ensure!(self.store.attempt_memory_job(job.id)? <= ATTEMPTS, "nobody could finish with it");
        let project = self.store.project(job.project)?;
        let settings = self.memory_settings();
        let brief = self.prompts().render(
            "memory.extract",
            &[
                ("transcript", &job.text),
                ("existing", &self.existing(job.project)?),
                ("rejected", &self.rejected(job.project)?),
                (
                    "rules",
                    &rules(
                        project.folders.iter().map(|folder| &*folder.path),
                        std::env::home_dir().as_deref(),
                    ),
                ),
                ("folders", &folders(&project)),
                ("max", &EXTRACT_MAX.to_string()),
            ],
        )?;
        // It reads nothing but the brief: somewhere without a project, whose
        // instructions would only cost more.
        let copy = tempfile::tempdir().context("a directory for the agent")?;
        let role = Role::find(EXTRACTOR).context("there is no such role")?;
        let title = match &job.plan {
            Some(PlanRef { plan, stage: Some(stage) }) => format!("Memories of {plan}/{stage}"),
            Some(PlanRef { plan, stage: None }) => format!("Memories of {plan}"),
            None => "Memories of work that ended".to_owned(),
        };
        let cwd = copy.path().to_path_buf();
        let new = NewAgent::new(project, role, title.clone(), brief, cwd);
        let agent = self.launch_agent(NewAgent {
            session: job.session.clone(),
            plan: job.plan.clone(),
            copy: Some(copy),
            others: Some(vec![]),
            choice: AgentChoice {
                backend: Some(settings.backend),
                model: Some(settings.model),
                effort: None,
            },
            limit: Some(EXTRACT_TIMEOUT),
            job: Some(job.id),
            ..new
        })?;
        self.memory_noted(job.project, "extracting", EXTRACTOR, &title, json!({"agent": agent.id}));
        Ok(())
    }

    /// The agent of a job ended. What it proposed is saved already.
    pub(crate) fn extracted(self: &Arc<Self>, job: i64, status: &AgentStatus) {
        // The next core goes on with it.
        if *status != AgentStatus::Interrupted {
            self.forget_job(job);
        }
        self.extractions.0.lock().remove(&job);
        self.run_extractions();
    }

    fn forget_job(&self, job: i64) {
        if let Err(e) = self.store.delete_memory_job(job) {
            log!("the work that ended: {e:#}");
        }
    }

    pub(super) fn scan(
        self: &Arc<Self>,
        project: ProjectId,
        focus: &str,
        choice: AgentChoice,
    ) -> Result<Agent> {
        ensure!(self.memory_settings().enabled, OFF);
        let project = self.store.project(project)?;
        let busy = || {
            let state = self.state();
            let mut agents = state.snapshot.agents.iter();
            let other = agents.find(|a| a.active() && a.role == SCANNER && a.project == project.id);
            other.map(|agent| agent.id.clone())
        };
        // Held until it is one of the agents, so that two can't start at once.
        let _scanning = self.remembering.lock();
        if let Some(other) = busy() {
            anyhow::bail!("agent {other} is already looking for memories in \"{}\"", project.name);
        }
        let focus = redact(focus.trim());
        let brief = self.prompts().render(
            "memory.scan",
            &[
                ("focus", &focus),
                ("folders", &folders(&project)),
                ("existing", &self.existing(project.id)?),
                ("max", &SCAN_MAX.to_string()),
            ],
        )?;
        let role = Role::find(SCANNER).context("there is no such role")?;
        let cwd = Self::canonical(&project.primary().context("the project has no folders")?.path)?;
        let title = match &*focus {
            "" => "Look for memories in the project".to_owned(),
            focus => clip(&format!("Look for memories: {focus}"), 100),
        };
        let (id, text) = (project.id, title.clone());
        let new = NewAgent::new(project, role, title, brief, cwd);
        let agent = self.launch_agent(NewAgent { choice, limit: Some(SCAN_TIMEOUT), ..new })?;
        self.memory_noted(id, "scanning", SCANNER, &text, json!({"agent": agent.id}));
        Ok(agent)
    }

    /// The titles that the user did not want, the last ones first.
    fn rejected(&self, project: ProjectId) -> Result<String> {
        let titles = self.store.rejected_titles(project, REJECTED_MAX)?;
        Ok(titles.iter().map(|title| format!("- {title}\n")).collect())
    }

    /// The titles that there are, saved or proposed, the last ones first.
    fn existing(&self, project: ProjectId) -> Result<String> {
        let saved = self.store.recent_memories(project, None, usize::MAX)?;
        let pending = self.store.proposals(project)?;
        let drafts = pending.iter().rev().map(|p| &p.draft).chain(saved.iter().map(|m| &m.draft));
        let mut text = String::new();
        for draft in drafts {
            if text.chars().count() + draft.title.chars().count() > EXISTING_MAX {
                break;
            }
            text += &format!("- {}\n", draft.title);
        }
        Ok(if text.is_empty() { "(none)".to_owned() } else { text })
    }
}

/// The instructions that the agents of a project get anyway, redacted. Claude
/// Code reads also the ones above a folder: inside the home of the user, so do we.
fn rules<'a>(folders: impl IntoIterator<Item = &'a Path>, home: Option<&Path>) -> String {
    let mut seen = BTreeSet::new();
    let mut texts: Vec<String> = vec![];
    for folder in folders {
        let above = folder.ancestors().skip(1);
        let above = above.take_while(|dir| home.is_some_and(|home| *dir != home && dir.starts_with(home)));
        for dir in std::iter::once(folder).chain(above) {
            for name in RULES {
                // Most of them are not there, and one is often a link to another.
                let Ok(path) = dir.join(name).canonicalize() else { continue };
                if !seen.insert(path.clone()) {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else { continue };
                texts.push(redact(text.trim()));
            }
        }
    }
    texts.join("\n\n").chars().take(RULES_MAX).collect()
}

/// Their names, if there are several to choose from.
fn folders(project: &Project) -> String {
    match &project.folders[..] {
        [_] => String::new(),
        folders => folders.iter().map(|folder| &*folder.alias).collect::<Vec<_>>().join(", "),
    }
}

/// Where Claude Code keeps a conversation.
fn conversation(claude_dir: &Path, id: &str) -> Option<PathBuf> {
    let file = format!("{id}.jsonl");
    let mut dirs = fs::read_dir(claude_dir.join("projects")).ok()?.flatten();
    dirs.find_map(|dir| Some(dir.path().join(&file)).filter(|path| path.is_file()))
}

fn read_talk(path: &Path, after: Option<&str>) -> Result<Talk> {
    let open = || format!("reading {}", path.display());
    let mut file = File::open(path).with_context(open)?;
    let size = file.metadata().with_context(open)?.len();
    // What is cut in the middle is not JSON, so it is skipped.
    file.seek(SeekFrom::Start(size.saturating_sub(TRANSCRIPT_MAX))).with_context(open)?;
    let mut talk = Talk::default();
    let mut lines = BufReader::new(file.take(TRANSCRIPT_MAX));
    let mut line = vec![];
    while lines.read_until(b'\n', &mut line).with_context(open)? > 0 {
        if let Ok(event) = serde_json::from_slice::<Value>(&line) {
            hear(&mut talk, &event, after);
        }
        line.clear();
    }
    Ok(talk)
}

/// Adds what somebody said, if it is after that time.
fn hear(talk: &mut Talk, event: &Value, after: Option<&str>) {
    let who = match event["type"].as_str() {
        Some("user") => "USER",
        Some("assistant") => "AGENT",
        _ => return,
    };
    // Not theirs: what Claude Code adds, and the work of subagents.
    if event["isMeta"] == true || event["isSidechain"] == true {
        return;
    }
    // Always in the same form, so they compare as texts.
    let at = event["timestamp"].as_str();
    if at.zip(after).is_some_and(|(at, after)| at <= after) {
        return;
    }
    let content = &event["message"]["content"];
    let blocks = content.as_array().into_iter().flatten().filter(|block| block["type"] == "text");
    let texts: Vec<_> =
        content.as_str().into_iter().chain(blocks.filter_map(|block| block["text"].as_str())).collect();
    let text = texts.join("\n");
    let text = text.trim();
    // Its own commands, such as /clear, come in tags.
    if text.is_empty() || text.starts_with("<command-") || text.starts_with("<local-command-") {
        return;
    }
    talk.text += &format!("{who}: {text}\n\n");
    talk.until = at.map(str::to_owned).or(talk.until.take());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(who: &str, at: u32, content: Value) -> Value {
        json!({"type": who, "timestamp": format!("2026-12-23T10:00:{at:02}.000Z"), "message": {"content": content}})
    }

    #[test]
    fn only_what_they_say_to_each_other_counts() {
        let events = [
            said("user", 1, json!("Fix it")),
            said("user", 2, json!([{"type": "tool_result", "content": "a file"}])),
            said("assistant", 3, json!([{"type": "tool_use"}, {"type": "text", "text": "Done"}])),
            said("user", 4, json!("<command-name>/clear</command-name>")),
            json!({"type": "user", "isMeta": true, "message": {"content": "meta"}}),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": "sub"}}),
            json!({"type": "summary", "summary": "x"}),
            json!([1]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jsonl");
        let lines: Vec<_> = events.iter().map(Value::to_string).collect();
        fs::write(&path, format!("{}\nnot json\n", lines.join("\n"))).unwrap();
        let talk = read_talk(&path, None).unwrap();
        assert_eq!(talk.text, "USER: Fix it\n\nAGENT: Done\n\n");
        // What was read before is not read again.
        assert_eq!(read_talk(&path, talk.until.as_deref()).unwrap(), Talk::default());
        let last = read_talk(&path, Some("2026-12-23T10:00:01.000Z")).unwrap();
        assert_eq!(last.text, "AGENT: Done\n\n");
    }

    #[test]
    fn of_a_long_conversation_the_end_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jsonl");
        let long = said("assistant", 1, json!("x".repeat(TRANSCRIPT_MAX as usize)));
        fs::write(&path, format!("{long}\n{}\n", said("assistant", 2, json!("The end")))).unwrap();
        assert_eq!(read_talk(&path, None).unwrap().text, "AGENT: The end\n\n");
        assert!(read_talk(&dir.path().join("nope"), None).is_err());
    }

    #[test]
    fn the_rules_of_a_project_are_the_ones_that_its_agents_get() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let api = home.join("work/api");
        fs::create_dir_all(&api).unwrap();
        let write = |path: &str, text: &str| fs::write(home.join(path), text).unwrap();
        write("CLAUDE.md", "of the home");
        write("work/CLAUDE.md", "of the workspace");
        write("work/api/CLAUDE.md", "of the api, password=hunter2secret9");
        // Two folders of the same workspace: what is above is there once.
        let folders = [&*api, &*api];
        assert_eq!(rules(folders, Some(home)), "of the api, password=[REDACTED]\n\nof the workspace");
        assert!(!rules(folders, None).contains("workspace"), "nothing above without a home");
        write("work/api/CLAUDE.md", &"x".repeat(RULES_MAX * 2));
        assert_eq!(rules(folders, Some(home)).len(), RULES_MAX);
        assert_eq!(rules([], Some(home)), "");
    }

    #[test]
    fn finds_a_conversation() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(conversation(dir.path(), "c-1"), None);
        let file = dir.path().join("projects/-w-api/c-1.jsonl");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "").unwrap();
        assert_eq!(conversation(dir.path(), "c-1"), Some(file));
    }
}
