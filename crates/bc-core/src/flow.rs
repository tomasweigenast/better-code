//! Takes a change from its task to its commits: does what [`Machine`] says,
//! and tells it what happened.
//!
//! Every step is saved before anything is done about it. What is done runs on
//! threads of its own, each one for a revision of the flow: if it is not the
//! one of now when the thread ends, nobody needs it any more.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bc_agents::Role;
use bc_domain::approval::Draft;
use bc_domain::memory::SESSION_TIMEOUT;
use bc_domain::{Action, Machine, Message, Outcome, config, guard, judge, wants_compaction};
use bc_proto::{
    Activity, Agent, AgentChoice, AgentStatus, Before, Change, CheckState, ChecksDecision, Flow, FlowStart,
    MessagesBy, Origin, Project, ProjectConfig, ProjectId, REVIEW_MAX, RepoChanges, RepoCommit,
    SessionChecks, SessionKind, Stage, Step, StepKind, Trace, TracePlace, now,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agents::NewAgent;
use crate::changes::{Trail, label};
use crate::core::{Process, State};
use crate::git::{Base, Changes, Git, Repo, repos};
use crate::live::{self, clip};
use crate::messages::Typed;
use crate::notes::Caller;
use crate::usage::VERSION;
use crate::{Core, log};

/// How long a session has to say that it received a message.
const RECEIVE_TIME: Duration = Duration::from_secs(30);
/// How long a git that an earlier core started has to end.
pub(crate) const OLD_GIT_TIME: Duration = Duration::from_secs(60);

/// The tools of Claude that change a file.
const EDITS: [&str; 4] = ["Edit", "MultiEdit", "Write", "NotebookEdit"];

/// Of why a risk is not real, or the checks are not needed, in characters.
const REASON_MAX: usize = 2000;

const NO_TASK: &str = "the session has no task";
const TOO_MANY_OLD: &str = "too many files had changed before the task to show them all: \
    commit them, or have git ignore them, first";

const CHANGED: &str = "The files changed since you saw them.";

/// A flow, and what clients don't see of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FlowState {
    pub machine: Machine,
    /// The repositories when it started.
    pub base: BTreeMap<PathBuf, Base>,
    /// The fingerprints of what the user sees.
    shown: BTreeMap<PathBuf, String>,
    /// The proposed messages.
    messages: BTreeMap<PathBuf, String>,
    /// The agent that writes them.
    writer: Option<String>,
    /// Approved, and not made yet.
    commits: Vec<RepoCommit>,
    making: Option<Making>,
    /// The messages that the plan gives. Nobody has to write these.
    #[serde(default)]
    pub planned: BTreeMap<PathBuf, String>,
    /// The session that was told all that the work is about. Any other needs
    /// more than the last message.
    #[serde(default)]
    pub told: Option<String>,
    /// Whoever does it ended without a word, and was already told to go on.
    #[serde(default)]
    pub nudged: bool,
    /// The task run of a flow with a task that is not a stage: what its session
    /// and its checks use is counted for it.
    #[serde(default)]
    pub task_run: Option<i64>,
}

/// Where a flow works, and by which rules.
pub(crate) struct Site {
    pub project: Project,
    pub repos: Vec<Repo>,
    pub config: ProjectConfig,
}

/// A commit that git may have made if nobody says what became of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Making {
    root: PathBuf,
    before: Option<String>,
}

/// What there is to commit.
#[derive(Default)]
pub(crate) struct Look {
    pub repos: Vec<RepoChanges>,
    shown: BTreeMap<PathBuf, String>,
    pub problem: Option<String>,
}

impl Look {
    /// The repositories where the task changed something, and nobody said how
    /// to call it.
    fn without_message(&self, messages: &BTreeMap<PathBuf, String>) -> impl Iterator<Item = &RepoChanges> {
        let missing = |repo: &&RepoChanges| repo.commit.is_none() && !messages.contains_key(&repo.root);
        let missing = self.repos.iter().filter(missing);
        missing.filter(|repo| repo.more_files > 0 || repo.files.iter().any(|f| f.before != Before::Yes))
    }
}

/// What the briefs say about the work, and what a review has to open.
struct About {
    variables: Vec<(&'static str, String)>,
    to_read: Vec<String>,
}

impl FlowState {
    /// For a session without a task: nothing is known of what was there before.
    pub fn none(project: ProjectId) -> Self {
        Self::new(Machine::adopt(String::new(), project, "", None), BTreeMap::new())
    }

    pub fn new(machine: Machine, base: BTreeMap<PathBuf, Base>) -> Self {
        Self {
            machine,
            base,
            shown: BTreeMap::new(),
            messages: BTreeMap::new(),
            writer: None,
            commits: vec![],
            making: None,
            planned: BTreeMap::new(),
            told: None,
            nudged: false,
            task_run: None,
        }
    }

    pub fn flow(&self) -> &Flow {
        self.machine.flow()
    }

    /// The task that the session gets with a prompt, if it is one.
    pub fn arriving_task(&self, payload: &Value) -> Option<String> {
        match self.machine.arriving(payload["prompt"].as_str()?)? {
            Message::Task(task) => Some(task.clone()),
            _ => None,
        }
    }

    /// Empty if nobody has it.
    fn session(&self) -> &str {
        self.flow().session.as_deref().unwrap_or_default()
    }

    /// Approved, and not made yet.
    pub fn commits(&self) -> Vec<RepoCommit> {
        self.commits.clone()
    }

    fn show(&mut self, look: &mut Look) {
        self.shown = std::mem::take(&mut look.shown);
        self.writer = None;
    }
}

impl Site {
    pub fn new(project: Project) -> Self {
        Self { repos: repos(&project), config: project.config.clone(), project }
    }

    /// To look at what is not committed yet, whatever came before.
    pub fn committing(mut self) -> Self {
        self.repos.iter_mut().for_each(|repo| repo.since = None);
        self
    }

    /// To look only at the changes.
    pub fn unguarded(&self) -> Self {
        let config = ProjectConfig { guard: false, ..self.config.clone() };
        Self { project: self.project.clone(), repos: self.repos.clone(), config }
    }
}

impl State {
    /// The flow that a session works for.
    pub fn session_flow(&self, session: &str) -> Option<String> {
        let own = self.flows.get(session).map(|flow| flow.flow().id.clone());
        own.or_else(|| {
            let plan = self.snapshot.session(session)?.plan.as_ref()?.flow();
            let flow = self.flows.get(&plan)?;
            (flow.flow().session.as_deref() == Some(session)).then_some(plan)
        })
    }

    /// Whether a turn of the session that ends with background work is not the
    /// end of its task.
    pub fn waits_on_background(&self, session: &str) -> bool {
        let flow = self.session_flow(session).and_then(|id| self.flows.get(&id));
        flow.is_some_and(|flow| flow.machine.waits_on_background())
    }

    /// The flow whose work an agent does, not the ones that it only checks.
    pub fn agent_flow(&self, agent: &str) -> Option<String> {
        let mut flows = self.flows.values().map(FlowState::flow);
        flows.find(|flow| flow.agent.as_deref() == Some(agent)).map(|flow| flow.id.clone())
    }
}

impl Core {
    // What clients ask for.

    pub(crate) fn start_flow(self: &Arc<Self>, session: &str, start: FlowStart) -> Result<Flow> {
        let project = {
            let state = self.state();
            free_session(&state, session)?
        };
        let known = !matches!(start, FlowStart::Checks);
        let base = self.bases(&repos(&self.store.project(project)?), known)?;
        let mut state = self.state();
        free_session(&state, session)?;
        let (text, took) = match start {
            FlowStart::Next => {
                let task = next_task(&state, project, session);
                task.map(|(id, text)| (text, Some(id))).context("no task in the queue is for this session")?
            }
            FlowStart::Task(id) => {
                let task = state.snapshot.tasks.iter().find(|t| t.id == id && t.project == project);
                let task = task.with_context(|| format!("there is no task t{id} in the queue"))?;
                (task.text.clone(), Some(id))
            }
            FlowStart::Text(text) => {
                ensure!(!text.trim().is_empty(), "the task is empty");
                (text.trim().to_owned(), None)
            }
            FlowStart::Checks => {
                let machine = Machine::adopt(session.to_owned(), project, "", None);
                self.begin(&mut state, FlowState::new(machine, base), None)?;
                self.turn_over(&mut state, session, false);
                return flow_of(&state, session);
            }
        };
        let (machine, actions) = Machine::start(session.to_owned(), project, text);
        self.begin(&mut state, FlowState::new(machine, base), took)?;
        self.perform(&state, session, actions);
        flow_of(&state, session)
    }

    pub(crate) fn stop_flow(self: &Arc<Self>, session: &str) -> Result<()> {
        let mut state = self.state();
        let flow = state.flows.get(session).context(NO_TASK)?;
        if let Some(plan) = &flow.flow().plan {
            bail!("it is part of a plan: use `bcode plan cancel {}`", plan.plan);
        }
        ensure!(flow.flow().stage != Stage::Committing, "it is being committed: wait a moment");
        let agents = working_agents(flow);
        self.close_flow(&mut state, session, "stopped")?;
        drop(state);
        self.stop_agents(&agents);
        Ok(())
    }

    /// Whoever runs in the session says that its work is done. Returns also the
    /// repositories whose commit message it still has to propose.
    pub(crate) fn ready(
        self: &Arc<Self>,
        origin: &Origin,
        summary: &str,
        review: Option<&str>,
    ) -> Result<(Flow, Vec<String>)> {
        let Caller { agent, session, .. } = self.caller(origin)?;
        ensure!(!summary.trim().is_empty(), "say what changed: bcode ready \"<summary>\"");
        ensure!(
            review.is_none_or(|review| review.chars().count() <= REVIEW_MAX),
            "the review is longer than {REVIEW_MAX} characters: keep 3 to 5 short points, a sentence each"
        );
        if let Some(agent) = agent {
            return self.agent_ready(&agent.id, summary, review);
        }
        let session = session.context("run it from the session that finished")?;
        ensure!(session.kind == SessionKind::Claude, "only a session of Claude can say that it finished");
        let id = &session.id;
        let flow = self.state().session_flow(id);
        ensure!(flow.is_some() || session.plan.is_none(), "its stage is not at work: nobody waits for this");
        if let Some(flow) = &flow {
            let mut state = self.state();
            ensure!(!self.is_paused(&state, flow), "its plan is stopped: the user has to start it again");
            self.step(&mut state, flow, |flow, _| flow.machine.ready(summary, review))?;
        } else {
            let base = self.bases(&repos(&self.store.project(session.project)?), false)?;
            let mut state = self.state();
            let machine = Machine::volunteer(id.to_owned(), session.project, summary, review);
            self.begin(&mut state, FlowState::new(machine, base), None)?;
        }
        let flow = flow.unwrap_or_else(|| id.clone());
        let missing = self.without_message(&flow)?;
        let mut state = self.state();
        if !is_busy(&state, id) {
            // The user said it, after the turn.
            self.turn_over(&mut state, &flow, false);
        }
        Ok((flow_of(&state, &flow)?, missing))
    }

    /// The same for the agent that does a stage of a plan. Its checks begin
    /// when it ends.
    fn agent_ready(
        self: &Arc<Self>,
        agent: &str,
        summary: &str,
        review: Option<&str>,
    ) -> Result<(Flow, Vec<String>)> {
        let id = {
            let mut state = self.state();
            let id = state.agent_flow(agent);
            let id = id.context("only who does the work says that it finished: use `bcode result`")?;
            // A stopped agent may take a moment to end.
            let stopped = state.flows.get(&id).is_none_or(|flow| flow.flow().stage == Stage::Stopped);
            ensure!(!stopped && !self.is_paused(&state, &id), "its stage was stopped: nobody waits for this");
            self.step(&mut state, &id, |flow, _| flow.machine.ready(summary, review))?;
            id
        };
        let missing = self.without_message(&id)?;
        let flow = flow_of(&self.state(), &id)?;
        Ok((flow, missing))
    }

    /// Whoever does the work says that a risk of its checks is not real. An
    /// agent that only checks it, or the user, cannot.
    pub(crate) fn dismiss_risk(self: &Arc<Self>, origin: &Origin, risk: &str, reason: &str) -> Result<()> {
        let length = reason.trim().chars().count();
        ensure!(
            length <= REASON_MAX,
            "the reason has {length} characters, at most {REASON_MAX}: say it shorter"
        );
        let Caller { agent, session, .. } = self.caller(origin)?;
        let mut state = self.state();
        let id = match (&agent, &session) {
            (Some(agent), _) => state.agent_flow(&agent.id),
            (None, Some(session)) => state.session_flow(&session.id),
            (None, None) => None,
        };
        let id = id.context("only who does the work can dismiss a risk of it")?;
        self.step(&mut state, &id, |flow, _| flow.machine.dismiss(risk.trim(), reason).map(|()| vec![]))
    }

    /// The repositories with changes whose commit message is up to the session,
    /// and is missing.
    fn without_message(&self, id: &str) -> Result<Vec<String>> {
        let Some(flow) = self.state().flows.get(id).cloned() else { return Ok(vec![]) };
        let site = self.site(&flow)?;
        if !by_session(&site.config) {
            return Ok(vec![]);
        }
        let look = self.look(&site.committing().unguarded(), &flow, &flow.messages);
        Ok(look.without_message(&flow.messages).map(|repo| repo.name.clone()).collect())
    }

    /// The message that an agent, or the session, wrote for a commit.
    pub(crate) fn propose(
        self: &Arc<Self>,
        origin: &Origin,
        repo: Option<&str>,
        message: &str,
    ) -> Result<()> {
        let message = message.trim();
        ensure!(!message.is_empty(), "the message is empty");
        let mut state = self.state();
        let writer = |agent: &String| state.flows.values().find(|flow| flow.writer.as_ref() == Some(agent));
        let writer = origin.agent.as_ref().and_then(writer);
        let flow = writer.or_else(|| {
            let id = match (&origin.agent, &origin.session) {
                (Some(agent), _) => state.agent_flow(agent),
                (None, Some(session)) => state.session_flow(session),
                (None, None) => None,
            };
            let flow = state.flows.get(&id?)?;
            state.config(flow).is_ok_and(|config| by_session(&config)).then_some(flow)
        });
        let flow = flow.context("nobody asked you for a commit message")?;
        let stage = flow.flow().stage;
        let late = matches!(stage, Stage::Drafting | Stage::Approval | Stage::Committing | Stage::Clearing);
        ensure!(writer.is_some() || !late, "it is too late: the user already sees the messages");
        let id = flow.flow().id.clone();
        let Site { repos: all, config, .. } = state.site(flow, self.store.project(flow.flow().project)?)?;
        let found = match repo {
            Some(name) => all.iter().find(|repo| repo.name == name || repo.root == Path::new(name)),
            None => all.first().filter(|_| all.len() == 1),
        };
        let names: Vec<_> = all.iter().map(|repo| repo.name.as_str()).collect();
        let found = found.with_context(|| format!("say which one with --repo: {}", names.join(", ")))?;
        if config.guard
            && let Some(trace) = guard::in_message(message).first()
        {
            // It can still write another one.
            bail!("the message must not say \"{}\": write it without that", trace.text);
        }
        self.step(&mut state, &id, |flow, _| {
            flow.messages.insert(found.root.clone(), message.to_owned());
            Ok(vec![])
        })
    }

    pub(crate) fn decide_checks(
        self: &Arc<Self>,
        origin: &Origin,
        session: &str,
        revision: u64,
        how: ChecksDecision,
    ) -> Result<()> {
        let flow = self.state().flows.get(session).cloned().context(NO_TASK)?;
        if how == ChecksDecision::Run && flow.flow().stage == Stage::Approval {
            return self.check_again(origin, &flow, revision);
        }
        // The session does not answer what the user is asked.
        if how != ChecksDecision::Run || flow.flow().stage == Stage::AskChecks {
            self.only_user(origin)?;
        }
        let mut state = self.state();
        self.step(&mut state, session, |flow, config| flow.machine.decide_checks(revision, how, config))
    }

    /// What a session does with the checks of its own work.
    pub(crate) fn session_checks(
        self: &Arc<Self>,
        origin: &Origin,
        how: SessionChecks,
        why: Option<&str>,
    ) -> Result<()> {
        let why = why.unwrap_or_default().trim();
        let length = why.chars().count();
        ensure!(
            length <= REASON_MAX,
            "the reason has {length} characters, at most {REASON_MAX}: say it shorter"
        );
        let Caller { agent, session, .. } = self.caller(origin)?;
        ensure!(agent.is_none(), "only the session that does the work can say this");
        let session = session.context("run it from the session that does the work")?.id;
        let mut state = self.state();
        let id = state.session_flow(&session).context(NO_TASK)?;
        ensure!(!self.is_paused(&state, &id), "its plan is stopped: the user has to start it again");
        self.step(&mut state, &id, |flow, _| flow.machine.session_checks(how, why))?;
        if !is_busy(&state, &session) {
            // The user said it, after the turn.
            self.turn_over(&mut state, &id, false);
        }
        Ok(())
    }

    /// What a session that the user wrote to has to know of its checks, which
    /// run meanwhile.
    pub(crate) fn checks_hint(&self, state: &State, session: &str) -> Option<String> {
        let flow = state.flows.get(&state.session_flow(session)?)?;
        if !flow.machine.is_talking() {
            return None;
        }
        let checks: Vec<_> = flow.flow().checks.iter().map(|check| check.name.as_str()).collect();
        self.prompts().render("hooks.checks_running", &[("checks", &checks.join(", "))]).ok()
    }

    /// The user wants the checks that could not run, now that they can.
    fn check_again(self: &Arc<Self>, origin: &Origin, flow: &FlowState, revision: u64) -> Result<()> {
        self.only_user(origin)?;
        // It asks git: without the lock.
        let changed = self.is_changed(flow);
        let mut state = self.state();
        self.step(&mut state, &flow.flow().id, |flow, config| {
            flow.machine.check_again(revision, changed, config)
        })
    }

    pub(crate) fn approve_flow(
        self: &Arc<Self>,
        origin: &Origin,
        session: &str,
        revision: u64,
        mut commits: Vec<RepoCommit>,
    ) -> Result<()> {
        self.only_user(origin)?;
        let flow = self.state().flows.get(session).cloned().context(NO_TASK)?;
        flow.machine.check_approval(revision)?;
        let config = self.site(&flow)?.config;
        if !config.commit {
            commits.clear();
        }
        let mut roots = vec![];
        for commit in &commits {
            let repo = flow.flow().repos.iter().find(|repo| repo.root == commit.root);
            let repo = repo.with_context(|| format!("{} has no changes to commit", commit.root.display()))?;
            ensure!(repo.commit.is_none(), "{} was already committed", repo.name);
            ensure!(!roots.contains(&&commit.root), "{} is there twice", repo.name);
            roots.push(&commit.root);
        }

        let git = self.git();
        let mut made = vec![];
        for repo in flow.flow().repos.iter().filter(|repo| repo.commit.is_none()) {
            let changes = git.changes(&repo.root).with_context(|| repo.name.clone())?;
            if flow.shown.get(&repo.root) != Some(&changes.fingerprint()) {
                self.show_again(session, revision, &commits, CHANGED.to_owned());
                bail!("the files changed since you saw them: look at them again");
            }
            let Some(commit) = commits.iter().find(|commit| commit.root == repo.root) else { continue };
            if let Some(path) = changes.unknown(&commit.leave_out) {
                bail!("{path} is not one of the changes of {}", repo.name);
            }
            if changes.has_any(&commit.leave_out) {
                ensure!(!commit.message.trim().is_empty(), "{} needs a commit message", repo.name);
                self.refuse_traces(&config, &changes, commit).with_context(|| repo.name.clone())?;
                // With nothing left out, the user wants all of them.
                let unseen = hides_old(repo) && !commit.leave_out.is_empty();
                ensure!(!unseen, "{}: {TOO_MANY_OLD}", repo.name);
                made.push(commit.clone());
            }
        }
        let mut state = self.state();
        self.step(&mut state, session, |flow, config| {
            let actions = flow.machine.approve(revision, made.clone(), config)?;
            flow.commits = made;
            Ok(actions)
        })
    }

    pub(crate) fn reject(self: &Arc<Self>, id: &str, revision: u64, feedback: &str) -> Result<()> {
        let mut state = self.state();
        if state.flows.get(id).is_some_and(|flow| flow.flow().plan.is_some()) {
            return self.reject_stage(&mut state, id, revision, feedback);
        }
        let running = state.snapshot.session(id).is_some_and(|session| session.running());
        ensure!(running, "session {id} is not running: resume it first, to tell it why");
        self.step(&mut state, id, |flow, _| flow.machine.reject(revision, feedback))
    }

    pub(crate) fn diff(&self, id: &str, root: &Path, path: Option<&str>) -> Result<String> {
        let flow = self.state().flows.get(id).cloned().context(NO_TASK)?;
        // What the user is shown to commit.
        let repo = self.site(&flow)?.committing().repos.into_iter().find(|repo| repo.root == root);
        let repo = repo.with_context(|| format!("{} is not a repository of the project", root.display()))?;
        self.git().changes(&repo.root)?.patch(path)
    }

    /// What would be committed in each repository if the user approved it as it
    /// was shown. If the files changed since, the user is asked again instead.
    pub(crate) fn approval_diff(self: &Arc<Self>, id: &str, revision: u64) -> Result<Vec<(String, String)>> {
        let flow = self.state().flows.get(id).cloned().context(NO_TASK)?;
        flow.machine.check_approval(revision)?;
        let mut draft = Draft::default();
        draft.update(flow.flow());
        let git = self.git();
        let mut patches = vec![];
        for commit in draft.commits(flow.flow()) {
            let Some(repo) = flow.flow().repos.iter().find(|repo| repo.root == commit.root) else { continue };
            let changes = git.changes(&repo.root).with_context(|| repo.name.clone())?;
            if flow.shown.get(&repo.root) != Some(&changes.fingerprint()) {
                self.show_again(id, revision, &[], CHANGED.to_owned());
                bail!("the files changed since you saw them: look at them again");
            }
            patches.push((repo.name.clone(), changes.patch_without(&commit.leave_out)?));
        }
        Ok(patches)
    }

    pub(crate) fn set_config(
        &self,
        origin: &Origin,
        project: ProjectId,
        new: ProjectConfig,
    ) -> Result<Project> {
        self.only_user(origin)?;
        let new = config::check(new)?;
        let registry = self.registry()?;
        for step in new.checks.iter().flatten() {
            let backend = step.choice.backend.as_deref().unwrap_or(bc_agents::CLAUDE);
            registry.check(backend, step.choice.effort.as_deref()).with_context(|| step.name.clone())?;
        }
        let backend = new.writer.backend.as_deref().unwrap_or(bc_agents::CLAUDE);
        registry.check(backend, new.writer.effort.as_deref()).context("the commit messages")?;
        let mut state = self.state();
        self.store.set_config(project, &new)?;
        let project = self.store.project(project)?;
        Ok(self.publish_project(&mut state, project))
    }

    /// What decides about the work of the agents is not up to them.
    pub(crate) fn only_user(&self, origin: &Origin) -> Result<()> {
        let session = origin.session.as_deref();
        let in_claude = {
            let state = self.state();
            let session = session.and_then(|id| state.snapshot.session(id));
            session.is_some_and(|session| session.kind == SessionKind::Claude)
        };
        ensure!(origin.agent.is_none() && !in_claude, "only the user can do this");
        Ok(())
    }

    // What happens.

    /// A hook of the session. After its state is up to date.
    pub(crate) fn flow_hook(
        self: &Arc<Self>,
        state: &mut State,
        session: &str,
        event: &str,
        payload: &Value,
    ) {
        let Some(id) = state.session_flow(session) else { return };
        if self.is_paused(state, &id) {
            return;
        }
        let id = id.as_str();
        let text = |name: &str| payload[name].as_str().unwrap_or_default();
        match event {
            "UserPromptSubmit" => {
                let prompt = text("prompt");
                self.step_or_log(state, id, |flow, _| flow.machine.prompted(prompt));
            }
            "PostToolUse" if EDITS.contains(&text("tool_name")) => {
                self.step_or_log(state, id, |flow, _| {
                    flow.machine.edited();
                    vec![]
                });
            }
            "Stop" => {
                let background =
                    !live::background_tasks(payload).is_empty() || !state.awaited(session).is_empty();
                self.turn_over(state, id, background);
            }
            // A turn that the user cut has no other end.
            // A reminder while background work runs is not the end of the turn.
            "Notification" if text("notification_type") == "idle_prompt" => {
                let background =
                    state.snapshot.session(session).is_some_and(|s| s.live.state == Activity::Background);
                if !background {
                    self.turn_over(state, id, false);
                }
            }
            "SessionStart" if text("source") == "clear" => {
                self.step_or_log(state, id, |flow, config| flow.machine.cleared(config));
            }
            _ => {}
        }
    }

    /// Agents wrote to the session, not the user.
    pub(crate) fn flow_mailed(self: &Arc<Self>, state: &mut State, session: &str) {
        let Some(id) = state.session_flow(session) else { return };
        if !self.is_paused(state, &id) {
            self.step_or_log(state, &id, |flow, _| {
                flow.machine.mailed();
                vec![]
            });
        }
    }

    fn turn_over(self: &Arc<Self>, state: &mut State, id: &str, background: bool) {
        let Some(flow) = state.flows.get(id) else { return };
        // Its background work ends first: then Claude Code starts a new turn.
        if background && flow.machine.waits_on_background() {
            return;
        }
        if !flow.machine.is_question() {
            self.step_or_log(state, id, |flow, config| flow.machine.turn_ended(true, config));
            return;
        }
        // Whether something changed takes a while to know.
        let session = flow.session().to_owned();
        let (flow, turn) = (flow.clone(), prompts(state, &session));
        self.spawn(id, move |core, id| {
            let changed = core.is_changed(&flow);
            let mut state = core.state();
            if prompts(&state, &session) == turn && revision(&state, id) == Some(flow.flow().revision) {
                core.step_or_log(&mut state, id, |flow, config| flow.machine.turn_ended(changed, config));
            }
        });
    }

    pub(crate) fn flow_session_ended(self: &Arc<Self>, state: &mut State, session: &str) {
        let Some(id) = state.session_flow(session) else { return };
        self.step_or_log(state, &id, |flow, config| flow.machine.session_ended(config));
    }

    /// The user brought the session back.
    pub(crate) fn flow_session_resumed(self: &Arc<Self>, session: &str) {
        let mut state = self.state();
        let Some(id) = state.session_flow(session) else { return };
        self.step_or_log(&mut state, &id, |flow, _| flow.machine.session_resumed());
    }

    /// Goes on with everything after a restart, once the sessions are back.
    pub(crate) fn resume_flows(self: &Arc<Self>) {
        let mut state = self.state();
        let of_sessions = state.flows.values().filter(|flow| flow.flow().plan.is_none());
        let ids: Vec<_> = of_sessions.map(|flow| flow.flow().id.clone()).collect();
        for id in ids {
            let running = state.snapshot.session(&id).is_some_and(|session| session.running());
            self.step_or_log(&mut state, &id, |flow, config| {
                if !running {
                    // What it says to do is part of what goes on below.
                    flow.machine.session_ended(config);
                }
                flow.machine.resume(flow.commits.clone(), config)
            });
        }
    }

    // The steps.

    /// Changes the flow of a session, saves it, and starts what comes next. If
    /// it cannot be saved, nothing happened.
    pub(crate) fn step(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        change: impl FnOnce(&mut FlowState, &ProjectConfig) -> Result<Vec<Action>>,
    ) -> Result<()> {
        let old = state.flows.get(id).context(NO_TASK)?;
        let config = state.config(old)?;
        let mut new = old.clone();
        let actions = change(&mut new, &config)?;
        // The new ones are not to be stopped.
        let agents = if actions.contains(&Action::StopAgents) { working_agents(old) } else { vec![] };
        let differs = new != *old;
        let moved = new.flow().revision != old.flow().revision;
        let grew = new.machine.settled().len() > old.machine.settled().len();
        if grew && let Some(plan) = new.flow().plan.as_ref().map(|plan| plan.plan.clone()) {
            // The risks that the user answered are kept for the rest of the plan.
            let settled = new.machine.settled().to_vec();
            if let Err(e) = self.change_plan(state, &plan, |plan| {
                merge_settled(&mut plan.settled, &settled);
                Ok(())
            }) {
                log!("the answered risks of plan {plan}: {e:#}");
            }
        }
        if differs {
            if moved {
                new.machine.flow_mut().since = now();
            }
            self.save(state, new, None)?;
            self.follow_flow(state, id);
        }
        if !agents.is_empty() {
            self.spawn(id, move |core, _| core.stop_agents(&agents));
        }
        self.perform(state, id, actions);
        Ok(())
    }

    /// The same for what happens, which nobody waits an answer about.
    pub(crate) fn step_or_log(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        change: impl FnOnce(&mut FlowState, &ProjectConfig) -> Vec<Action>,
    ) {
        if state.flows.contains_key(id)
            && let Err(e) = self.step(state, id, |flow, config| Ok(change(flow, config)))
        {
            log!("the flow {id}: {e:#}");
        }
    }

    /// The same from a thread that works for a revision. False if it is not
    /// the one of now.
    pub(crate) fn step_at(
        self: &Arc<Self>,
        id: &str,
        at: u64,
        change: impl FnOnce(&mut FlowState, &ProjectConfig) -> Vec<Action>,
    ) -> bool {
        let mut state = self.state();
        let current = !state.closing && revision(&state, id) == Some(at);
        current && self.step(&mut state, id, |flow, config| Ok(change(flow, config))).is_ok()
    }

    fn save(&self, state: &mut State, new: FlowState, took: Option<i64>) -> Result<()> {
        let flow = new.flow().clone();
        self.store.save_flow(&flow, &serde_json::to_value(&new)?, took)?;
        let old = state.flows.insert(flow.id.clone(), new);
        if old.is_none_or(|old| *old.flow() != flow) {
            self.publish(state, Change::Flow(Box::new(flow)));
        }
        Ok(())
    }

    /// The first step of a flow, which takes its task out of the queue.
    pub(crate) fn begin(&self, state: &mut State, mut new: FlowState, took: Option<i64>) -> Result<()> {
        let of = new.machine.flow();
        if new.task_run.is_none()
            && of.plan.is_none()
            && let Some(task) = &of.task
        {
            let (project, title) = (of.project, clip(task, 200));
            new.task_run = Some(self.store.add_task_run(project, &title, now())?);
        }
        let flow = new.machine.flow_mut();
        flow.since = now();
        // Never one that a thread of an earlier flow works for.
        let last = state.flows.get(&flow.id).map_or(0, |old| old.flow().revision);
        flow.revision = (now() as u64).max(last + 1);
        let (id, project, task) = (flow.id.clone(), flow.project, flow.task.clone());
        self.save(state, new, took)?;
        if took.is_some() {
            self.publish_queue(state, project)?;
        }
        let title = task.map(|task| clip(&task, 200));
        self.record(project, Some(&id), "flow.start", json!({"task": title}));
        Ok(())
    }

    pub(crate) fn close_flow(&self, state: &mut State, id: &str, how: &str) -> Result<()> {
        self.store.delete_flow(id)?;
        if let Some(flow) = state.flows.remove(id) {
            // The last exports of the session still belong to its task.
            if let (Some(task), Some(session)) = (flow.task_run, flow.flow().session.as_deref()) {
                Self::task_ended(state, session, task);
            }
            self.record(flow.flow().project, Some(id), "flow.end", json!({"how": how}));
            self.publish(state, Change::FlowClosed(id.to_owned()));
        }
        Ok(())
    }

    /// Runs on a thread of its own, without the lock.
    pub(crate) fn spawn(self: &Arc<Self>, id: &str, work: impl FnOnce(&Arc<Self>, &str) + Send + 'static) {
        let (core, session) = (Arc::clone(self), id.to_owned());
        let thread = thread::Builder::new().name(format!("flow-{id}"));
        if let Err(e) = thread.spawn(move || work(&core, &session)) {
            log!("the flow {id}: {e}");
        }
    }

    pub(crate) fn perform(self: &Arc<Self>, state: &State, id: &str, actions: Vec<Action>) {
        let Some(at) = revision(state, id) else { return };
        for action in actions {
            self.spawn(id, move |core, id| match action {
                Action::Send(message) => core.tell(id, at, &message),
                Action::Check(steps) => core.run_checks(id, at, steps),
                Action::Compact => core.compact(id),
                // `step` does it, which knows the ones of before.
                Action::StopAgents => {}
                Action::Draft { messages } => core.draft(id, at, messages),
                Action::Commit(commits) => core.commit(id, at, &commits),
                Action::Clear => core.clear(id, at),
                Action::Next => core.next(id, at),
                Action::Done if core.is_stage(id) => core.stage_done(id, at),
                Action::Done => {
                    let mut state = core.state();
                    if revision(&state, id) == Some(at)
                        && let Err(e) = core.close_flow(&mut state, id, "done")
                    {
                        log!("the flow {id}: {e:#}");
                    }
                    drop(state);
                    core.remember_session(id, None);
                }
            });
        }
    }

    // What the session has to be told.

    pub(crate) fn wording(&self, message: &Message) -> Result<String> {
        let prompts = self.prompts();
        let text = match message {
            Message::Task(text) => text.clone(),
            Message::Fix { checks, findings } => {
                let checks = checks.join(", ");
                prompts.render("workflow.fix", &[("checks", &checks), ("findings", findings)])?
            }
            Message::Reject(feedback) if feedback.is_empty() => {
                prompts.render("workflow.reject_empty", &[])?
            }
            Message::Reject(feedback) => prompts.render("workflow.reject", &[("feedback", feedback)])?,
            Message::Continue => prompts.render("workflow.continue", &[])?,
            Message::Decide => prompts.render("workflow.decide_checks", &[])?,
        };
        Ok(text)
    }

    /// The same with how to say that it is done, if there is something to do.
    pub(crate) fn with_ready(&self, message: &Message, text: &str) -> Result<String> {
        if *message == Message::Decide {
            return Ok(text.to_owned());
        }
        Ok(format!("{text}\n\n{}", self.prompts().render("workflow.ready", &[])?))
    }

    fn tell(self: &Arc<Self>, id: &str, at: u64, message: &Message) {
        if self.is_stage(id) {
            return self.tell_stage(id, at, message);
        }
        // While the session gets free. The hook that takes the message does not
        // wait for a model.
        let search = match message {
            Message::Task(task) => self.search_ahead(id, task),
            _ => None,
        };
        let text = self.wording(message).and_then(|text| self.with_ready(message, &text));
        let told = text.and_then(|text| self.say(id, at, id, &text, search));
        if let Err(e) = told {
            self.step_at(id, at, |flow, _| {
                flow.machine.stopped(&format!("{e:#}"));
                vec![]
            });
        }
    }

    /// Writes a message to the session that works for a flow, and waits until
    /// it takes it. Before, waits a little for a `search` to end.
    pub(crate) fn say(
        self: &Arc<Self>,
        id: &str,
        at: u64,
        session: &str,
        text: &str,
        search: Option<Receiver<()>>,
    ) -> Result<()> {
        if !self.wait_free(id, at, session)? {
            return Ok(());
        }
        if let Some(search) = search.filter(|search| search.try_recv() == Err(TryRecvError::Empty)) {
            let _ = search.recv_timeout(SESSION_TIMEOUT);
            // Meanwhile the user can have written something.
            if !self.wait_free(id, at, session)? {
                return Ok(());
            }
        }
        self.send_text(session, text, true)?;
        let received = self.wait_flow(id, at, RECEIVE_TIME, |flow| flow.machine.unsent().is_none());
        ensure!(received, "The session did not take the message: look at its terminal.");
        Ok(())
    }

    /// Waits until the session can read a message. False if the flow went on
    /// without it.
    fn wait_free(&self, id: &str, at: u64, session: &str) -> Result<bool> {
        let mut state = self.state();
        loop {
            if state.closing || revision(&state, id) != Some(at) {
                return Ok(false);
            }
            let running = state.snapshot.session(session).is_some_and(|session| session.running());
            ensure!(running, "The session ended before it finished.");
            // Until it says something, it may be asking whether to trust the folder.
            // Nor while a message of an agent is on its way: they would be one.
            let is_free =
                |process: &Process| process.hooked && !process.typed.as_ref().is_some_and(Typed::is_arriving);
            if state.processes.get(session).is_some_and(is_free) && !is_busy(&state, session) {
                break;
            }
            self.changed.wait(&mut state);
        }
        drop(state);
        thread::sleep(self.config.settle);
        Ok(true)
    }

    /// Waits for something about a revision of a flow. True also if it is over.
    fn wait_flow(&self, id: &str, at: u64, limit: Duration, what: impl Fn(&FlowState) -> bool) -> bool {
        let end = Instant::now() + limit;
        let mut state = self.state();
        while !state.closing && state.flows.get(id).is_some_and(|f| f.flow().revision == at && !what(f)) {
            if self.changed.wait_until(&mut state, end).timed_out() {
                return false;
            }
        }
        true
    }

    fn compact(self: &Arc<Self>, id: &str) {
        let (config, session, used, checks) = {
            let state = self.state();
            let flow = state.flows.get(id).map(FlowState::flow).filter(|flow| flow.stage == Stage::Checking);
            let session = flow.and_then(|flow| state.snapshot.session(flow.session.as_deref()?));
            let (Some(flow), Some(session)) = (flow, session) else { return };
            if !session.running() || is_busy(&state, &session.id) {
                return;
            }
            let Some(Ok(config)) = state.flows.get(id).map(|flow| state.config(flow)) else { return };
            let checks: Vec<_> = flow.checks.iter().map(|check| check.name.clone()).collect();
            (config, session.id.clone(), session.live.context, checks.join(", "))
        };
        if !wants_compaction(config.compact_above, used) {
            return;
        }
        let compact = self.prompts().render("workflow.compact", &[("checks", &checks)]);
        let sent = compact.and_then(|text| {
            let line = text.lines().map(str::trim).collect::<Vec<_>>().join(" ");
            self.send_text(&session, &format!("/compact {line}"), true)
        });
        if let Err(e) = sent {
            log!("compacting session {session}: {e:#}");
        }
    }

    fn clear(self: &Arc<Self>, id: &str, at: u64) {
        let cleared = || -> Result<()> {
            if self.wait_free(id, at, id)? {
                self.send_text(id, "/clear", true)?;
                // The hook that starts the new conversation goes on.
                self.wait_flow(id, at, self.config.clear_timeout, |_| false);
            }
            Ok(())
        };
        if let Err(e) = cleared() {
            log!("clearing session {id}: {e:#}");
        }
        self.step_at(id, at, |flow, config| flow.machine.cleared(config));
    }

    /// Takes the next task of the queue, or ends.
    fn next(self: &Arc<Self>, id: &str, at: u64) {
        let next = || -> Result<()> {
            let Some(project) = self.state().flows.get(id).map(|flow| flow.flow().project) else {
                return Ok(());
            };
            let base = self.bases(&repos(&self.store.project(project)?), true)?;
            let mut state = self.state();
            if state.closing || revision(&state, id) != Some(at) {
                return Ok(());
            }
            let running = state.snapshot.session(id).is_some_and(|session| session.running());
            let Some((task, text)) = next_task(&state, project, id).filter(|_| running) else {
                return self.close_flow(&mut state, id, "done");
            };
            let (machine, actions) = Machine::start(id.to_owned(), project, text);
            self.begin(&mut state, FlowState::new(machine, base), Some(task))?;
            self.perform(&state, id, actions);
            Ok(())
        };
        if let Err(e) = next() {
            // The queue is as it was: the user can start it again.
            log!("the next task of session {id}: {e:#}");
            let mut state = self.state();
            if revision(&state, id) == Some(at) {
                let _ = self.close_flow(&mut state, id, "failed");
            }
        }
    }

    // The checks.

    fn run_checks(self: &Arc<Self>, id: &str, at: u64, steps: Vec<Step>) {
        let Some(flow) = self.state().flows.get(id).cloned() else { return };
        // What the last round said of the criteria does not count for the code as
        // it is now, nor what a review that did not end said. The checks after
        // a review, and the ones that run again without it, keep what it said.
        let of = flow.flow().plan.clone().filter(|of| of.stage.is_some());
        if let Some(of) = of.filter(|_| !flow.machine.is_reviewed()) {
            let mut state = self.state();
            self.forget_reviews(&mut state, &of);
        }
        let context = self.context(&flow);
        for step in steps {
            let trail = Arc::default();
            let started = match &context {
                Ok(context) => self.start_check(&flow, &context.variables, &step, Arc::clone(&trail)),
                Err(e) => Err(anyhow!("{e:#}")),
            };
            let agent = match started {
                Ok(agent) => agent.id,
                Err(e) => {
                    self.check_ended(id, at, &step, Outcome::error(format!("{e:#}")));
                    continue;
                }
            };
            let current = self.step_at(id, at, |flow, _| {
                flow.machine.set_agent(&step.name, &agent);
                vec![]
            });
            if !current {
                self.stop_agents(&[agent]);
                continue;
            }
            let to_read = match (&context, step.kind) {
                (Ok(context), StepKind::Review) => context.to_read.clone(),
                _ => vec![],
            };
            self.spawn(id, move |core, id| {
                if let Some(mut outcome) = core.outcome(&agent) {
                    let trail = std::mem::take(&mut *trail.lock());
                    outcome.unread = trail.unread(to_read);
                    outcome.denied = trail.denied;
                    core.check_ended(id, at, &step, outcome);
                }
            });
        }
    }

    /// Goes on with what came out of a check, and writes it down to compare versions.
    fn check_ended(self: &Arc<Self>, id: &str, at: u64, step: &Step, outcome: Outcome) {
        let (unread, denied) = (outcome.unread.len(), outcome.denied.len());
        let mut ended = None;
        let current = self.step_at(id, at, |flow, config| {
            let round = flow.flow().round;
            let actions = flow.machine.checked(&step.name, step.kind == StepKind::Tests, outcome, config);
            let check = flow.flow().checks.iter().find(|check| check.name == step.name);
            let data = json!({
                "name": step.name,
                "role": check_role(step),
                // As the risks that the user answered leave it.
                "state": check.map(|check| check.state),
                "round": round,
                "unread": unread,
                "denied": denied,
                "task": flow.task_run,
                "plan": flow.flow().plan.as_ref().map(|of| &of.plan),
                "version": VERSION,
            });
            ended = Some((flow.flow().project, data));
            actions
        });
        if let Some((project, data)) = ended.filter(|_| current) {
            self.record(project, Some(id), "flow.check", data);
        }
    }

    /// Waits for an agent that checks something. None if it has to start again.
    fn outcome(&self, agent: &str) -> Option<Outcome> {
        let status = self.wait_agent(agent);
        let judged = status.and_then(|status| {
            let outcome = judge(&status, self.store.agent_notes(agent)?);
            let answer = self.store.agent_answer(agent)?.unwrap_or_default();
            Ok(outcome.map(|mut outcome| {
                if outcome.state == CheckState::Error && status == AgentStatus::Done && !answer.is_empty() {
                    let summary = outcome.summary.unwrap_or_default();
                    outcome.summary = Some(format!("{summary}: {}", clip(&answer, 300)));
                }
                outcome
            }))
        });
        judged.unwrap_or_else(|e| Some(Outcome::error(format!("{e:#}"))))
    }

    /// How the work of an agent ended.
    pub(crate) fn wait_agent(&self, id: &str) -> Result<AgentStatus> {
        let mut state = self.state();
        while state.work.contains_key(id) {
            self.changed.wait(&mut state);
        }
        drop(state);
        Ok(self.existing_agent(id)?.status)
    }

    /// What every brief says about the work.
    fn context(&self, flow: &FlowState) -> Result<About> {
        let site = self.site(flow)?;
        let (git, all) = (self.git(), site.repos);
        let (mut before, mut to_read) = (vec![], vec![]);
        for repo in &all {
            let base = flow.base.get(&repo.root).cloned().unwrap_or_default();
            let changes = git.changes_since(&repo.root, repo.since.as_deref());
            let changes = changes.with_context(|| repo.name.clone())?;
            to_read.extend(changes.to_read(&base).iter().map(|path| label(&all, repo, path)));
            let old = changes.files(&base).0.into_iter().filter(|file| file.before == Before::Yes);
            before.extend(old.map(|file| format!("- {}", repo.root.join(file.path).display())));
        }
        let repos: Vec<_> =
            all.iter().map(|repo| format!("- {}: {}", repo.name, repo.root.display())).collect();
        let ends_plan = flow.flow().plan.as_ref().is_some_and(|of| of.stage.is_none());
        let variables = vec![
            ("repos", if repos.len() > 1 { repos.join("\n") } else { String::new() }),
            ("before", before.join("\n")),
            ("prompt", flow.machine.request()),
            ("summary", flow.flow().summary.clone().unwrap_or_default()),
            ("tests_by", self.tests_by(flow.flow()).to_owned()),
            // Each stage runs the tests of its change; all of them run once, at the end of the plan.
            ("whole", if ends_plan { "yes".into() } else { String::new() }),
            ("criteria", flow.flow().plan.clone().map(|of| self.criteria(&of)).unwrap_or_default()),
            ("settled", flow.machine.settled_brief()),
            ("dismissed", flow.machine.dismissed_brief()),
        ];
        Ok(About { variables, to_read })
    }

    fn start_check(
        self: &Arc<Self>,
        flow: &FlowState,
        context: &[(&'static str, String)],
        step: &Step,
        trail: Arc<Mutex<Trail>>,
    ) -> Result<Agent> {
        let known = |name: &str| match name {
            "tests_by" | "whole" => step.kind == StepKind::Tests,
            "criteria" => matches!(step.kind, StepKind::Review | StepKind::Tests),
            "dismissed" => step.kind == StepKind::Review,
            _ => true,
        };
        let mut variables: Vec<_> = context
            .iter()
            .filter(|(name, _)| known(name))
            .map(|(name, text)| (*name, text.as_str()))
            .collect();
        let key = match step.kind {
            StepKind::Review => "workflow.review_brief",
            StepKind::Tests => "workflow.tests_brief",
            StepKind::Custom => {
                variables.extend([("name", step.name.as_str()), ("instructions", step.prompt.as_str())]);
                "workflow.custom_brief"
            }
        };
        let brief = self.prompts().render(key, &variables)?;
        let about = flow.flow().task.as_deref().or(flow.flow().summary.as_deref()).unwrap_or("The changes");
        let title = match step.kind {
            StepKind::Custom => format!("{}: {about}", step.name),
            _ => about.to_owned(),
        };
        self.start_worker(flow, check_role(step), &title, brief, step.choice.clone(), trail)
    }

    /// An agent that works for a flow, where its session does.
    pub(crate) fn start_worker(
        self: &Arc<Self>,
        flow: &FlowState,
        role: &str,
        title: &str,
        brief: String,
        choice: AgentChoice,
        trail: Arc<Mutex<Trail>>,
    ) -> Result<Agent> {
        let role = Role::find(role).with_context(|| format!("there is no role {role}"))?;
        let title = clip(title.lines().next().unwrap_or_default(), 100);
        if let Some(plan) = &flow.flow().plan {
            let new = self.stage_agent(plan, role, title, brief, choice, None)?;
            return self.launch_agent(NewAgent { trail, session: flow.flow().session.clone(), ..new });
        }
        let session = self.state().snapshot.session(&flow.flow().id).cloned();
        let session = session.context("the session was removed")?;
        let project = self.store.project(session.project)?;
        let cwd = Self::canonical(&session.cwd)?;
        let new = NewAgent::new(project, role, title, brief, cwd);
        self.launch_agent(NewAgent { session: Some(session.id), choice, trail, ..new })
    }

    pub(crate) fn stop_agents(&self, agents: &[String]) {
        for agent in agents {
            // It fails if it has just ended.
            let _ = self.stop_agent(agent);
        }
    }

    // The changes.

    pub(crate) fn git(&self) -> Git {
        Git { env: self.session_env().to_vec() }
    }

    /// The repositories of a project now, before a task. Without `known`, it is
    /// not known what was there before.
    fn bases(&self, repos: &[Repo], known: bool) -> Result<BTreeMap<PathBuf, Base>> {
        let git = self.git();
        let base = |root: &Path| match known {
            true => git.base(root),
            false => Ok(Base { head: git.head(root)?, changed: BTreeMap::new() }),
        };
        let bases = repos.iter().map(|repo| {
            let base = base(&repo.root).with_context(|| repo.name.clone())?;
            Ok((repo.root.clone(), base))
        });
        bases.collect()
    }

    /// Whether the files are not the ones that the user was shown. Any doubt
    /// counts.
    fn is_changed(&self, flow: &FlowState) -> bool {
        let site = self.site(flow).map(|site| site.committing().unguarded());
        let look = site.map(|site| self.look(&site, flow, &flow.messages));
        look.is_err() || look.is_ok_and(|look| look.problem.is_some() || look.shown != flow.shown)
    }

    /// Where a flow works now.
    pub(crate) fn site(&self, flow: &FlowState) -> Result<Site> {
        let project = self.store.project(flow.flow().project)?;
        self.state().site(flow, project)
    }

    pub(crate) fn look(&self, site: &Site, flow: &FlowState, messages: &BTreeMap<PathBuf, String>) -> Look {
        let git = self.git();
        let mut look = Look::default();
        let mut problems = vec![];
        for repo in site.repos.clone() {
            let done = flow.flow().repos.iter().find(|r| r.root == repo.root && r.commit.is_some());
            if let Some(done) = done {
                look.repos.push(done.clone());
                continue;
            }
            let message = messages.get(&repo.root).cloned().unwrap_or_default();
            let seen = || -> Result<Option<(RepoChanges, String)>> {
                let changes = git.changes_since(&repo.root, repo.since.as_deref())?;
                let base = flow.base.get(&repo.root).cloned();
                // It was not there when the task started.
                let base = base.unwrap_or_else(|| Base { head: changes.head.clone(), ..Base::default() });
                let made = git.made(&repo.root, base.head.as_deref())?;
                let (files, more_files) = changes.files(&base);
                if files.is_empty() && made.is_empty() {
                    return Ok(None);
                }
                let branch = git.branch(&repo.root)?;
                let mut traces = vec![];
                if site.config.guard {
                    traces.extend(made.iter().chain([&message]).flat_map(|text| guard::in_message(text)));
                    traces.extend(branch.iter().flat_map(|branch| guard::in_branch(branch)));
                    let old = files.iter().filter(|file| file.before == Before::Yes);
                    traces.extend(changes.traces(&old.map(|file| file.path.clone()).collect::<Vec<_>>())?);
                }
                let made = made.iter().filter_map(|text| text.lines().next().map(str::to_owned)).collect();
                let repo = RepoChanges {
                    root: repo.root.clone(),
                    name: repo.name.clone(),
                    branch,
                    message,
                    files,
                    more_files,
                    made,
                    traces,
                    commit: None,
                };
                Ok(Some((repo, changes.fingerprint())))
            };
            match seen() {
                Ok(None) => {}
                Ok(Some((changes, fingerprint))) => {
                    if hides_old(&changes) {
                        problems.push(format!("{}: {TOO_MANY_OLD}", repo.name));
                    }
                    look.shown.insert(repo.root, fingerprint);
                    look.repos.push(changes);
                }
                Err(e) => problems.push(format!("{}: {e:#}", repo.name)),
            }
        }
        look.problem = Some(problems.join("; ")).filter(|problems| !problems.is_empty());
        look
    }

    /// Finds out what changed, and has the messages of the commits written.
    fn draft(self: &Arc<Self>, id: &str, at: u64, with_messages: bool) {
        let Some(flow) = self.state().flows.get(id).cloned() else { return };
        let mut messages = flow.messages.clone();
        let mut drafted = || -> Result<Option<Look>> {
            let site = self.site(&flow)?.committing();
            let by = site.config.messages;
            if flow.writer.is_none() && by != MessagesBy::Session {
                // They are of other changes, unless this goes on after a restart.
                messages.clear();
            }
            for (root, message) in &flow.planned {
                messages.entry(root.clone()).or_insert_with(|| message.clone());
            }
            let mut look = self.look(&site, &flow, &messages);
            self.warn_outside(&flow, &look.repos);
            let missing: Vec<_> = look.without_message(&messages).cloned().collect();
            if !with_messages || missing.is_empty() {
                return Ok(Some(look));
            }
            let problem = match by {
                MessagesBy::Agent => None,
                MessagesBy::Session => Some("Write the commit message: the session did not propose one."),
                // It is the usual, unless nobody would ask.
                MessagesBy::User => site.config.auto_approve.then_some("Write the commit message."),
            };
            if by != MessagesBy::Agent {
                look.problem = look.problem.or(problem.map(str::to_owned));
                return Ok(Some(look));
            }
            let brief = self.commit_brief(&site.repos, &missing, &flow)?;
            let agent = self.start_worker(
                &flow,
                "commit",
                "Commit messages",
                brief,
                site.config.writer.clone(),
                Arc::default(),
            )?;
            let kept = messages.clone();
            let current = self.step_at(id, at, |flow, _| {
                (flow.writer, flow.messages) = (Some(agent.id.clone()), kept);
                vec![]
            });
            if !current {
                self.stop_agents(&[agent.id]);
                return Ok(None);
            }
            let status = self.wait_agent(&agent.id)?;
            let Some(flow) = self.state().flows.get(id).cloned() else { return Ok(None) };
            messages = flow.messages.clone();
            let mut look = self.look(&site, &flow, &messages);
            let failure = match status {
                AgentStatus::Interrupted => return Ok(None),
                AgentStatus::Failed { error } => format!(" ({error})"),
                AgentStatus::Stopped => " (its agent was stopped)".into(),
                _ => String::new(),
            };
            if look.problem.is_none() && missing.iter().any(|repo| !messages.contains_key(&repo.root)) {
                look.problem = Some(format!("Write the commit message: nobody proposed one{failure}."));
            }
            Ok(Some(look))
        };
        let mut look = match drafted() {
            Ok(Some(look)) => look,
            Ok(None) => return,
            Err(e) => Look { problem: Some(format!("{e:#}")), ..Look::default() },
        };
        self.step_at(id, at, |flow, config| {
            flow.show(&mut look);
            let actions = flow.machine.drafted(look.repos, look.problem, config);
            // The ones that need no user.
            flow.commits = actions.iter().find_map(commits_of).unwrap_or_default();
            actions
        });
    }

    /// Asks the user again, with what there is now and what they wrote.
    fn show_again(self: &Arc<Self>, id: &str, at: u64, commits: &[RepoCommit], reason: String) {
        let Some(flow) = self.state().flows.get(id).cloned() else { return };
        let mut messages = flow.messages.clone();
        messages.extend(commits.iter().map(|commit| (commit.root.clone(), commit.message.clone())));
        let mut look = match self.site(&flow) {
            Ok(site) => self.look(&site.committing(), &flow, &messages),
            Err(e) => Look { problem: Some(format!("{e:#}")), ..Look::default() },
        };
        let reason = look.problem.take().map_or(reason.clone(), |problem| format!("{reason} {problem}"));
        self.step_at(id, at, |flow, _| {
            flow.messages = messages;
            (flow.commits, flow.making) = (vec![], None);
            flow.show(&mut look);
            flow.machine.back_to_approval(look.repos, reason);
            vec![]
        });
    }

    fn refuse_traces(&self, config: &ProjectConfig, changes: &Changes, commit: &RepoCommit) -> Result<()> {
        if !config.guard {
            return Ok(());
        }
        let mut traces = guard::in_message(&commit.message);
        traces.extend(self.git().branch(&commit.root)?.iter().flat_map(|branch| guard::in_branch(branch)));
        traces.extend(changes.traces(&commit.leave_out)?);
        let Some(Trace { place, text }) = traces.first() else { return Ok(()) };
        let place = match place {
            TracePlace::Message => "the commit message",
            TracePlace::Branch => "the name of the branch",
            TracePlace::File(path) => path,
        };
        bail!("\"{text}\" in {place} tells that better-code or an AI was there")
    }

    fn commit(self: &Arc<Self>, id: &str, at: u64, commits: &[RepoCommit]) {
        // Two sessions may share a repository.
        let _one_at_a_time = self.committing.lock();
        for commit in commits {
            match self.commit_one(id, at, commit) {
                Ok(Some(made)) => {
                    let saved = self.step_at(id, at, |flow, _| {
                        flow.making = None;
                        flow.commits.retain(|other| other.root != commit.root);
                        let repos = &mut flow.machine.flow_mut().repos;
                        if let Some(repo) = repos.iter_mut().find(|repo| repo.root == commit.root) {
                            repo.commit = Some(made.clone());
                            repo.message = commit.message.clone();
                        }
                        vec![]
                    });
                    if !saved {
                        return;
                    }
                }
                Ok(None) => return,
                Err(e) => {
                    let name = commit.root.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    self.show_again(id, at, commits, format!("{name} was not committed: {e:#}"));
                    return;
                }
            }
        }
        self.step_at(id, at, |flow, config| flow.machine.committed(config));
    }

    /// The new commit. None if the flow is not there any more.
    fn commit_one(self: &Arc<Self>, id: &str, at: u64, commit: &RepoCommit) -> Result<Option<String>> {
        let Some(flow) = self.state().flows.get(id).cloned() else { return Ok(None) };
        let (git, root) = (self.git(), &commit.root);
        if let Some(making) = flow.making.as_ref().filter(|making| making.root == *root) {
            git.wait_unlocked(root, OLD_GIT_TIME)?;
            let made = git.was_committed(root, making.before.as_deref(), &commit.message)?;
            if made.is_some() {
                return Ok(made);
            }
        }
        let changes = git.changes(root)?;
        ensure!(flow.shown.get(root) == Some(&changes.fingerprint()), "its files changed after the approval");
        self.refuse_traces(&self.site(&flow)?.config, &changes, commit)?;
        let making = Making { root: root.clone(), before: changes.head.clone() };
        let saved = self.step_at(id, at, |flow, _| {
            flow.making = Some(making);
            vec![]
        });
        if !saved {
            return Ok(None);
        }
        let made = git.commit(&changes, commit)?;
        let data = json!({"repo": root, "commit": made});
        self.record(flow.flow().project, Some(id), "flow.commit", data);
        Ok(Some(made))
    }
}

/// Whether some of the files that the user can't see are from before the task:
/// the first ones of the list are.
fn hides_old(repo: &RepoChanges) -> bool {
    repo.more_files > 0 && repo.files.last().is_some_and(|file| file.before == Before::Yes)
}

/// Whether the session has to propose the commit messages.
fn by_session(config: &ProjectConfig) -> bool {
    config.commit && config.messages == MessagesBy::Session
}

fn commits_of(action: &Action) -> Option<Vec<RepoCommit>> {
    if let Action::Commit(commits) = action { Some(commits.clone()) } else { None }
}

pub(crate) fn revision(state: &State, id: &str) -> Option<u64> {
    state.flows.get(id).map(|flow| flow.flow().revision)
}

fn prompts(state: &State, id: &str) -> Option<(u64, u64)> {
    state.processes.get(id).map(|process| (process.run, process.prompts))
}

fn flow_of(state: &State, id: &str) -> Result<Flow> {
    state.flows.get(id).map(|flow| flow.flow().clone()).context(NO_TASK)
}

pub(crate) fn is_busy(state: &State, id: &str) -> bool {
    let busy = [Activity::Working, Activity::Permission, Activity::Compacting];
    state.snapshot.session(id).is_some_and(|session| session.running() && busy.contains(&session.live.state))
}

/// The project of a session that can start something.
fn free_session(state: &State, id: &str) -> Result<ProjectId> {
    let session = state.snapshot.session(id).with_context(|| format!("there is no session {id}"))?;
    ensure!(session.kind == SessionKind::Claude, "only a session of Claude can do a task");
    ensure!(session.running(), "session {id} is not running: resume it first");
    ensure!(!state.flows.contains_key(id), "session {id} already has a task");
    ensure!(!is_busy(state, id), "session {id} is working: wait until it ends its turn");
    Ok(session.project)
}

/// The first one that the session can take.
pub(crate) fn next_task(state: &State, project: ProjectId, session: &str) -> Option<(i64, String)> {
    let mut tasks = state.snapshot.tasks(project);
    let task = tasks.find(|task| task.session.as_deref().is_none_or(|only| only == session))?;
    Some((task.id, task.text.clone()))
}

/// The role of the agent that does a check.
fn check_role(step: &Step) -> &'static str {
    match step.kind {
        StepKind::Review => "review",
        StepKind::Tests => "tests",
        StepKind::Custom if step.edits => "step-edit",
        StepKind::Custom => "step",
    }
}

/// The agents that work for a flow.
pub(crate) fn working_agents(flow: &FlowState) -> Vec<String> {
    let checks = flow.flow().checks.iter().filter(|check| check.state == CheckState::Running);
    checks.filter_map(|check| check.agent.clone()).chain(flow.writer.clone()).collect()
}

/// Adds the risks that are not in the plan yet: stages that run at the same
/// time each add their own, and none loses the others.
fn merge_settled(plan: &mut Vec<bc_domain::Settled>, risks: &[bc_domain::Settled]) {
    for risk in risks {
        if !plan.iter().any(|known| known.id == risk.id) {
            plan.push(risk.clone());
        }
    }
}

#[cfg(test)]
mod settled_tests {
    use bc_domain::Settled;

    use super::merge_settled;

    fn risk(id: &str) -> Settled {
        Settled {
            id: id.into(),
            place: "a.rs".into(),
            text: "bug".into(),
            title: "a.rs bug".into(),
            answer: "ok".into(),
        }
    }

    #[test]
    fn parallel_stages_keep_each_others_risks() {
        let mut plan = vec![risk("R000001")];
        merge_settled(&mut plan, &[risk("R000002")]);
        merge_settled(&mut plan, &[risk("R000001"), risk("R000003")]);
        let ids: Vec<_> = plan.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["R000001", "R000002", "R000003"]);
    }
}
