//! Headless agents: a thread runs each one, and another writes down what it does.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_agents::command::{self, Ident};
use bc_agents::{
    Background, CLAUDE, Cancel, Event, ExecSpec, Handoff, OnStall, Prompts, Reason, Recorder, Registry, Role,
    RunError, Stopped, Task, handoff, presets, snapshot, validate_name, with_files,
};
use bc_proto::{
    Agent, AgentChoice, AgentStatus, BackendInfo, BackgroundCommand, Change, Delegated, Entry, Millis,
    Origin, PlanRef, Project, SessionId, SessionKind, Settings, StallReason, StartAgent, Usage, What, now,
};
use parking_lot::Mutex;
use serde_json::{Value, json};
use tempfile::TempDir;

use bc_domain::redact::redact;
use bc_domain::settings::{config_uses, needed_by};

use crate::changes::Trail;
use crate::core::State;
use crate::live::clip;
use crate::notes::Caller;
use crate::usage::{Stint, unknown_run};
use crate::{Core, claude, env, log};

/// Agents that ended and are still shown. The store has more.
pub(crate) const KEPT_AGENTS: usize = 50;

/// Entries that wait to be written. Then the agent waits, as with a full pipe.
const QUEUE: usize = 64;
/// What an agent does is written, and shown, this long after it at most.
const BATCH_TIME: Duration = Duration::from_millis(100);
const BATCH_ENTRIES: usize = 256;
/// Texts in the transcript are cut here: an entry must fit in a message.
const TEXT_MAX: usize = 4 << 20;
/// Between changes of [`Agent::doing`].
const DOING_TIME: Duration = Duration::from_millis(300);

/// What clients don't see of an agent that works.
pub(crate) struct Work {
    /// Of the run of now.
    cancel: Cancel,
    order: Option<Order>,
    /// Entries of its transcript that are in the store.
    written: u64,
    /// What the run of now used, and for what, until it ends.
    pub stint: Stint,
    /// When the last of its questions was closed.
    pub answered: Option<Instant>,
    pub trail: Arc<Mutex<Trail>>,
    /// Whether its hook told anything.
    pub hooked: bool,
    /// Whether the plan restricts this agent's writes.
    pub guards_writes: bool,
    /// Where a read agent works when it uses a temporary project copy.
    pub read_copy: Option<PathBuf>,
    /// The process of the agent that runs now, to find its commands.
    process: Option<Ident>,
    /// Its tool calls of the run, in order, so that a command can be found.
    tools: Vec<ToolCall>,
    /// Writes to its transcript while it runs, for what the user did to it.
    pub entries: Option<SyncSender<Entry>>,
    /// When it last asked for its messages, while it waits for one.
    pub listened: Option<Instant>,
}

/// A tool call of an agent.
pub(crate) struct ToolCall {
    id: String,
    name: String,
    /// What it was given: of Bash, the command.
    input: String,
    /// When it was logged, the start of its command if it runs one.
    at: Millis,
    /// When its result came.
    ended: Option<Millis>,
    /// Whether its command goes on in the background, as far as its answer says.
    background: bool,
}

/// The call whose command has to stop, and whether no other command of the
/// agent may be running. `live` are the calls that have theirs in the
/// background. Without `tool`, the only one that runs. None if it ended.
fn call_to_stop<'a>(
    tools: &'a [ToolCall],
    live: &[&str],
    tool: Option<&str>,
) -> Result<Option<(&'a ToolCall, bool)>> {
    let runs = |call: &&ToolCall| call.name == "Bash" && (call.ended.is_none() || live.contains(&&*call.id));
    let running: Vec<&ToolCall> = tools.iter().filter(runs).collect();
    let call = match (tool, running.as_slice()) {
        (Some(id), _) => {
            let call = tools.iter().rev().find(|call| call.id == id);
            let call = call.with_context(|| format!("the agent has no tool call {id}"))?;
            ensure!(call.name == "Bash", "{} is not a command", call.name);
            call
        }
        (None, []) => return Ok(None),
        (None, [only]) => only,
        (None, many) => {
            let list = many.iter().map(|call| format!("\n  {}  {}", call.id, clip(&call.input, 80)));
            bail!("{} commands run: say which one to stop:{}", many.len(), list.collect::<String>())
        }
    };
    if !runs(&call) {
        return Ok(None);
    }
    let twin = running.iter().any(|other| other.id != call.id && other.input == call.input);
    ensure!(!twin, "the agent runs the same command twice, so it is not known which process is of which");
    // One that was left in the background, but is not among the live ones yet,
    // may have started up to its answer. And start times are only near.
    let near = call.at - 2 * command::SLACK;
    let hidden = tools
        .iter()
        .any(|other| other.id != call.id && other.background && other.ended.is_some_and(|at| at >= near));
    Ok(Some((call, running.len() == 1 && !hidden)))
}

/// Makes the request of a run that stopped into the one of the agent that goes
/// on, with the idle time as it is set now.
fn take_over(request: &mut bc_agents::Request, choice: AgentChoice, idle: Option<Duration>) {
    request.backend = choice.backend;
    request.model = choice.model;
    request.effort = choice.effort;
    request.idle_timeout = idle;
}

/// Of a command in the background, how many characters are shown.
const COMMAND_MAX: usize = 300;
/// How long a command has to end after SIGTERM, before SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(2);

/// Some work for an agent.
pub(crate) struct NewAgent {
    pub project: Project,
    pub session: Option<SessionId>,
    /// The plan that it works for.
    pub plan: Option<PlanRef>,
    pub role: Role,
    /// What it is called in a list.
    pub title: String,
    /// What it was asked.
    pub brief: String,
    /// The same, with the files that it is about.
    pub input: String,
    pub cwd: PathBuf,
    /// A copy of `cwd` where it works instead.
    pub copy: Option<TempDir>,
    /// Other directories that it may use. None for the ones of the project.
    pub others: Option<Vec<PathBuf>>,
    pub choice: AgentChoice,
    /// Filled while it works.
    pub trail: Arc<Mutex<Trail>>,
    /// The longest it can take. Then it is stopped.
    pub limit: Option<Duration>,
    /// What it looks at for memories. Nobody waits for such an agent: if it
    /// can't go on, it fails instead of asking the user.
    pub job: Option<i64>,
    /// Whether a session asked for it.
    pub delegated: Delegated,
}

impl NewAgent {
    pub fn new(project: Project, role: Role, title: String, brief: String, cwd: PathBuf) -> Self {
        Self {
            project,
            session: None,
            plan: None,
            role,
            title,
            input: brief.clone(),
            brief,
            cwd,
            copy: None,
            others: None,
            choice: AgentChoice::default(),
            trail: Arc::default(),
            limit: None,
            job: None,
            delegated: Delegated::No,
        }
    }
}

/// What the user wants to happen with an agent.
enum Order {
    Stop,
    Switch(AgentChoice, Registry),
}

impl Work {
    pub fn interrupt(&self) {
        self.cancel.cancel();
    }

    /// What a backend said it used during the run, and with which model.
    pub fn add_spent(&mut self, usage: Usage, model: Option<String>) {
        self.stint.usage = self.stint.usage + usage;
        self.stint.model = model.or(self.stint.model.take());
    }

    /// The usage of the run so far, which is over for it. The task stays.
    pub fn take_stint(&mut self) -> Stint {
        let task = self.stint.task;
        std::mem::replace(&mut self.stint, Stint { task, ..Stint::default() })
    }
}

/// What the thread of an agent needs.
struct Job {
    request: bc_agents::Request,
    registry: Registry,
    cancel: Cancel,
    /// Nobody waits for it.
    background: bool,
    /// Where it works, if that is a copy.
    _copy: Option<TempDir>,
}

impl Core {
    /// Also one that is no longer shown.
    pub(crate) fn agent(&self, id: &str) -> Result<Option<Agent>> {
        let shown = self.state().snapshot.agent(id).cloned();
        if shown.is_some() { Ok(shown) } else { self.store.agent(id) }
    }

    pub(crate) fn existing_agent(&self, id: &str) -> Result<Agent> {
        self.agent(id)?.with_context(|| format!("there is no agent {id}"))
    }

    pub(crate) fn start_agent(self: &Arc<Self>, start: StartAgent) -> Result<Agent> {
        let StartAgent { origin, role: name, brief, files, choice, notify } = start;
        ensure!(origin.agent.is_none(), "delegated agents cannot delegate further");
        let mut roles = Role::all();
        roles.retain(|role| !role.internal);
        let Some(role) = roles.iter().find(|role| role.name == name).cloned() else {
            let names: Vec<_> = roles.iter().map(|role| role.name.as_str()).collect();
            bail!("unknown role \"{name}\" (available: {})", names.join(", "));
        };
        let title = brief.lines().map(str::trim).find(|line| !line.is_empty());
        let title = clip(title.context("the brief is empty")?, 100);
        ensure!(
            name != "read" || !files.is_empty(),
            "the read role needs files (use analyze when you don't know which)"
        );
        // Before anything that takes a while.
        let choice = clean(choice);
        self.registry()?.check(choice.backend.as_deref().unwrap_or(CLAUDE), choice.effort.as_deref())?;

        let Caller { project, session, .. } = self.caller(&origin)?;
        let project = self.store.project(project)?;
        let cwd = Self::canonical(&origin.directory)?;
        let input = match files.as_slice() {
            [] => brief.clone(),
            files => with_files(&self.prompts(), &brief, &cwd, files)?,
        };
        let copy = if name == "analyze" { Some(snapshot(&cwd, self.session_env())?) } else { None };
        // Of whoever asked, not of where they are: the user can be in a worktree too.
        let plan = session.as_ref().and_then(|s| s.plan.clone());
        let plan = plan.filter(|of| self.state().plan(&of.plan).is_ok());
        let others = match &plan {
            Some(of) => Some(self.state().folders(of, &project)?.besides(&cwd)),
            None => None,
        };
        // A shell can't be told anything.
        let delegated = match &session {
            Some(session) if session.kind == SessionKind::Claude && notify => Delegated::Notify,
            Some(session) if session.kind == SessionKind::Claude => Delegated::Yes,
            _ => Delegated::No,
        };
        let session = session.map(|s| s.id);
        let new = NewAgent::new(project, role, title, brief, cwd);
        self.launch_agent(NewAgent { session, plan, others, input, copy, choice, delegated, ..new })
    }

    /// Starts any agent, also the ones that nobody can ask for.
    pub(crate) fn launch_agent(self: &Arc<Self>, new: NewAgent) -> Result<Agent> {
        let NewAgent {
            project,
            session,
            plan,
            role,
            title,
            brief,
            input,
            cwd,
            copy,
            others,
            choice,
            trail,
            limit,
            job: memory_job,
            delegated,
        } = new;
        let choice = clean(choice);
        let backend = choice.backend.unwrap_or_else(|| CLAUDE.into());
        let registry = self.registry()?;
        registry.check(&backend, choice.effort.as_deref())?;
        let name = role.name.clone();
        let place = copy.as_ref().map_or(cwd.as_path(), TempDir::path);
        let mut request = bc_agents::Request::new(role, input, place);
        request.add_dirs =
            others.unwrap_or_else(|| claude::other_folders(&project, &cwd).into_iter().cloned().collect());
        let guarded = plan.is_some() && request.role.edits;
        request.claude_settings = claude::agent_hooks(&self.config.bc, guarded, delegated != Delegated::No);
        request.backend = Some(backend.clone());
        request.model = choice.model.clone();
        request.effort = choice.effort.clone();
        request.idle_timeout = self.idle_timeout();
        request.on_stall = OnStall::Fallback;

        let cancel = Cancel::new();
        let mut state = self.state();
        ensure!(!state.closing, "the core is stopping");
        let task = session.as_deref().and_then(|id| self.task_for(&state, id, Instant::now()));
        let agent = Agent {
            id: self.free_id(&state),
            project: project.id,
            session: session.filter(|id| state.snapshot.session(id).is_some()),
            role: name,
            title: redact(&title),
            cwd,
            backend,
            model: choice.model,
            effort: choice.effort,
            status: AgentStatus::Running,
            plan,
            doing: None,
            used_model: None,
            usage: Usage::default(),
            started_at: now(),
            ended_at: None,
            stalled_at: None,
            background: vec![],
            waits: false,
            delegated,
        };
        self.store.add_agent(&agent, &brief)?;
        if guarded {
            let (core, id) = (Arc::clone(self), agent.id.clone());
            request.hooked =
                Some(Arc::new(move || core.state().work.get(&id).is_none_or(|work| work.hooked)));
        }
        let stint = Stint { task, ..Stint::default() };
        let work = Work {
            cancel: cancel.clone(),
            order: None,
            written: 0,
            answered: None,
            trail,
            stint,
            hooked: false,
            guards_writes: guarded,
            read_copy: copy.as_ref().map(|_| request.cwd.clone()),
            process: None,
            tools: vec![],
            entries: None,
            listened: None,
        };
        state.work.insert(agent.id.clone(), work);
        self.publish(&mut state, Change::Agent(Box::new(agent.clone())));
        drop(state);
        let data =
            json!({"agent": agent.id, "role": agent.role, "backend": agent.backend, "title": agent.title});
        self.record(agent.project, agent.session.as_deref(), "agent.start", data);

        let (core, id) = (Arc::clone(self), agent.id.clone());
        let job = Job { request, registry, cancel, background: memory_job.is_some(), _copy: copy };
        let thread = thread::Builder::new().name(format!("agent-{id}"));
        let spawned = thread.spawn(move || {
            let work = catch_unwind(AssertUnwindSafe(|| core.work(&id, job)));
            let failed = || (AgentStatus::Failed { error: "better-code failed: see core.log".into() }, None);
            let (status, answer) = work.unwrap_or_else(|_| failed());
            if let (Some(answer), Some(agent)) = (&answer, core.agent(&id).ok().flatten()) {
                core.remember_agent(&agent, &brief, answer);
            }
            core.finish_agent(&mut core.state(), &id, status.clone(), answer.as_deref());
            if let Some(job) = memory_job {
                core.extracted(job, &status);
            }
        });
        if let Err(e) = spawned {
            let status = AgentStatus::Failed { error: format!("cannot start a thread: {e}") };
            self.finish_agent(&mut self.state(), &agent.id, status, None);
            anyhow::bail!("cannot start a thread for the agent: {e}");
        }
        if let Some(limit) = limit {
            self.stop_later(&agent.id, limit);
        }
        Ok(agent)
    }

    /// Keeps the tool calls of the run that is at work, and which of them ended.
    fn track_tool(&self, id: &str, entry: &Entry) {
        let mut state = self.state();
        let Some(work) = state.work.get_mut(id) else { return };
        match &entry.what {
            What::Tool { id, name, input, .. } => work.tools.push(ToolCall {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
                at: entry.at,
                ended: None,
                background: name == "Bash" && input.contains("run_in_background"),
            }),
            What::ToolResult { id, output, .. } => {
                let open = |call: &&mut ToolCall| call.ended.is_none() && call.id == *id;
                if let Some(call) = work.tools.iter_mut().rev().find(open) {
                    call.ended = Some(entry.at);
                    // Claude also sends to the background a command that takes long.
                    call.background |= call.name == "Bash" && output.contains("background");
                }
            }
            _ => {}
        }
    }

    /// Keeps what an agent has in the background.
    fn track_background(&self, id: &str, background: Background) {
        let mut state = self.state();
        let known = state.snapshot.agent(id).map(|agent| agent.background.clone()).unwrap_or_default();
        let Some(work) = state.work.get(id) else { return };
        let command = |task: Task| {
            let call = work.tools.iter().rev().find(|call| Some(&call.id) == task.tool.as_ref());
            let command = call.map_or(task.description, |call| call.input.clone());
            let command = clip(&redact(command.trim()), COMMAND_MAX);
            let before = known.iter().find(|old| old.tool == task.tool && old.command == command);
            let since = call.map(|call| call.at).or(before.map(|old| old.since)).unwrap_or_else(now);
            BackgroundCommand { tool: task.tool, command, since }
        };
        let commands: Vec<_> = background.tasks.into_iter().map(command).collect();
        self.update_agent(&mut state, id, |agent| {
            agent.background = commands;
            agent.waits = background.waiting;
        });
    }

    /// Stops the command of a tool call of an agent that runs it, and not the
    /// agent: the agent sees its command fail and goes on. Only the user can do
    /// it. `tool` None is the one command that runs.
    pub(crate) fn stop_command(&self, origin: &Origin, agent: &str, tool: Option<&str>) -> Result<String> {
        ensure!(
            origin.agent.is_none(),
            "only the user can stop a command: an agent can't stop its own commands or those of another agent"
        );
        let record = self.existing_agent(agent)?;
        ensure!(
            record.backend == CLAUDE,
            "the commands of a {} agent can't be stopped yet: stop the agent instead",
            record.backend
        );
        let (process, since, text, alone, entries) = {
            let state = self.state();
            let Some(work) = state.work.get(agent) else { return Ok("the agent is not working".into()) };
            // Its process is gone, though its last calls never got a result.
            if let Some(AgentStatus::Stalled { .. }) = state.snapshot.agent(agent).map(|agent| &agent.status)
            {
                return Ok(
                    "the agent stalled and was stopped: hand its work over to another one, or stop it".into(),
                );
            }
            let live = state.snapshot.agent(agent).map(|agent| &agent.background[..]).unwrap_or_default();
            let live: Vec<_> = live.iter().filter_map(|command| command.tool.as_deref()).collect();
            let Some((call, alone)) = call_to_stop(&work.tools, &live, tool)? else {
                return Ok("no such command is running: it already ended".into());
            };
            let Some(process) = work.process.clone() else { return Ok("the agent already ended".into()) };
            (process, call.at, call.input.clone(), alone, work.entries.clone())
        };
        match command::stop(&process, since, &text, alone, KILL_GRACE)? {
            Stopped::Ended => Ok("the command already ended".into()),
            Stopped::Ambiguous(n) => bail!(
                "the agent runs {n} commands, and it is not known if one is this one: it may wait for its turn. \
                 Wait for them, or stop the agent"
            ),
            Stopped::Killed(n) => {
                // The user sees it in the transcript, where the command was.
                let note = What::Note { text: "The user stopped this command. The agent goes on.".into() };
                if let Some(entries) = entries {
                    let _ = entries.send(Entry { at: now(), what: note });
                }
                Ok(format!("command stopped, with {n} processes in all"))
            }
        }
    }

    /// Stops an agent that is still at work after this long.
    fn stop_later(self: &Arc<Self>, id: &str, limit: Duration) {
        let (core, id, until) = (Arc::clone(self), id.to_owned(), Instant::now() + limit);
        let wait = move || {
            let mut state = core.state();
            while state.work.contains_key(&id) {
                if core.changed.wait_until(&mut state, until).timed_out() {
                    drop(state);
                    log!("agent {id} took more than {}s", limit.as_secs());
                    let _ = core.stop_agent(&id);
                    return;
                }
            }
        };
        if let Err(e) = thread::Builder::new().name("agent-limit".into()).spawn(wait) {
            log!("cannot start a thread: {e}");
        }
    }

    /// Everything that an agent does, whoever does it. When it returns, its
    /// transcript is complete and nothing of it runs.
    fn work(self: &Arc<Self>, id: &str, job: Job) -> (AgentStatus, Option<String>) {
        let (entries, written) = sync_channel(QUEUE);
        if let Some(work) = self.state().work.get_mut(id) {
            work.entries = Some(entries.clone());
        }
        thread::scope(|scope| {
            scope.spawn(|| self.write_transcript(id, written));
            let result = self.run_agent(id, job, entries);
            // The writer ends when no sender is left, so this one goes too.
            if let Some(work) = self.state().work.get_mut(id) {
                work.entries = None;
            }
            result
        })
    }

    fn run_agent(
        self: &Arc<Self>,
        id: &str,
        mut job: Job,
        entries: SyncSender<Entry>,
    ) -> (AgentStatus, Option<String>) {
        let prompts = self.prompts();
        let brief = job.request.brief.clone();
        let mut recorder = Recorder::default();
        if let Ok(Some(agent)) = self.agent(id) {
            // Here, and not when it is asked for: a model may be asked.
            let how = match agent.delegated {
                Delegated::No => None,
                _ => prompts.render("agent.messages", &[]).inspect_err(|e| log!("{e:#}")).ok(),
            };
            let parts = how.into_iter().chain(Some(self.agent_memory(&agent, &brief)));
            job.request.context = parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        }
        job.request.env = self.agent_env();
        job.request.vars = vec![
            ("BC_HOME".into(), self.config.home.to_string_lossy().into_owned()),
            ("BC_AGENT_ID".into(), id.to_owned()),
        ];
        let (core, asker) = (Arc::clone(self), id.to_owned());
        job.request.approve = Some(Arc::new(move |action| core.approve(&asker, action)));
        let (core, asker) = (Arc::clone(self), id.to_owned());
        job.request.waited = Some(Arc::new(move || {
            let state = core.state();
            let asking = state.snapshot.questions.iter().any(|q| q.agent.as_deref() == Some(&asker));
            let work = state.work.get(&asker)?;
            if asking { Some(Instant::now()) } else { work.answered.max(work.listened) }
        }));
        // If the writer is gone, so is what this is for.
        let note = |text| drop(entries.send(Entry { at: now(), what: What::Note { text } }));
        loop {
            let result =
                bc_agents::run(&job.registry, &prompts, &job.request, &job.cancel, |event| match event {
                    Event::Started { backend, identity, .. } => {
                        if let Some(work) = self.state().work.get_mut(id) {
                            work.process = identity;
                            work.tools.clear();
                        }
                        self.update_agent(&mut self.state(), id, |agent| {
                            if agent.backend != backend {
                                // A fallback, with its own defaults.
                                (agent.model, agent.effort) = (None, None);
                                agent.backend = backend;
                            }
                        });
                    }
                    Event::Entry(entry) => {
                        self.track_tool(id, &entry);
                        recorder.record(&entry.what);
                        let _ = entries.send(shortened(entry));
                    }
                    Event::Background(background) => self.track_background(id, background),
                    Event::Usage { usage, model } => self.agent_spent(&mut self.state(), id, usage, model),
                    Event::Ended => {
                        self.track_background(id, Background::default());
                        self.close_questions(&mut self.state(), |q| q.agent.as_deref() == Some(id));
                    }
                });
            let error = match result {
                Ok(answer) => {
                    if let Some(work) = self.state().work.get(id) {
                        work.trail.lock().denied = answer.denied;
                    }
                    return (AgentStatus::Done, Some(answer.text));
                }
                Err(error) => error,
            };
            if let RunError::Unavailable { .. } = error {
                if job.background {
                    return (AgentStatus::Failed { error: error.to_string() }, None);
                }
                note(error.to_string());
            }
            let reason = match &error {
                RunError::Cancelled => "the user chose another agent".to_owned(),
                error => error.to_string(),
            };
            let (previous, choice) = match self.next_order(id, error) {
                Ok((previous, choice, registry, cancel)) => {
                    (job.registry, job.cancel) = (registry, cancel);
                    (previous, choice)
                }
                Err(status) => return (status, None),
            };
            note(format!("The user handed the work over to {}", choice.backend.as_deref().unwrap_or(CLAUDE)));
            let from = [Some(previous.backend), previous.model];
            let from = from.into_iter().flatten().collect::<Vec<_>>().join("/");
            let previous = Handoff {
                brief: &brief,
                from: &from,
                reason: &reason,
                cwd: &job.request.cwd,
                env: &job.request.env,
            };
            job.request.brief = match handoff(&prompts, &previous, &recorder) {
                Ok(brief) => brief,
                Err(e) => return (AgentStatus::Failed { error: format!("{e:#}") }, None),
            };
            take_over(&mut job.request, choice, self.idle_timeout());
        }
    }

    /// What to do after a run that did not answer: go on as the user chose, in
    /// place of the agent that is returned, or end. Waits for the user if it
    /// is up to them.
    fn next_order(
        self: &Arc<Self>,
        id: &str,
        error: RunError,
    ) -> Result<(Agent, AgentChoice, Registry, Cancel), AgentStatus> {
        let mut state = self.state();
        // Once: it wakes up here for whatever changes, and that is not another stall.
        let stalled_at = now();
        let mut told = false;
        loop {
            let closing = state.closing;
            let work = state.work.get_mut(id).ok_or(AgentStatus::Stopped)?;
            match work.order.take() {
                Some(Order::Stop) => return Err(AgentStatus::Stopped),
                _ if closing => return Err(AgentStatus::Interrupted),
                Some(Order::Switch(choice, registry)) => {
                    let cancel = Cancel::new();
                    work.cancel = cancel.clone();
                    let previous = state.snapshot.agent(id).cloned().ok_or(AgentStatus::Stopped)?;
                    // The run of the previous one ends here: its row and the new state of the agent go together.
                    let stint = state.work.get_mut(id).map(Work::take_stint).unwrap_or_default();
                    let row = self.run_row(&previous, stint);
                    let next = Agent {
                        status: AgentStatus::Running,
                        backend: choice.backend.clone().unwrap_or_else(|| CLAUDE.into()),
                        model: choice.model.clone(),
                        effort: choice.effort.clone(),
                        doing: None,
                        stalled_at: None,
                        background: vec![],
                        waits: false,
                        // What the run used is already shown: only its unknown cost is new.
                        usage: previous.usage + unknown_run(&row),
                        ..previous.clone()
                    };
                    if let Err(e) = self.store.end_agent(&next, None, &row) {
                        log!("saving agent {id}: {e:#}");
                    }
                    self.publish(&mut state, Change::Agent(Box::new(next)));
                    return Ok((previous, choice, registry, cancel));
                }
                None => {}
            }
            let (reason, detail) = match &error {
                RunError::Unavailable { reason: Reason::Stalled, detail, .. } => {
                    (StallReason::Silent, detail)
                }
                RunError::Unavailable { reason: Reason::UsageLimit, detail, .. } => {
                    (StallReason::UsageLimit, detail)
                }
                RunError::Failed(error) => return Err(AgentStatus::Failed { error: error.clone() }),
                RunError::Cancelled => return Err(AgentStatus::Stopped),
            };
            self.update_agent(&mut state, id, |agent| {
                // The last thing it did stays: the user decides with it.
                agent.status = AgentStatus::Stalled { reason, detail: detail.clone() };
                agent.stalled_at = Some(stalled_at);
            });
            if !std::mem::replace(&mut told, true)
                && let Some(agent) = state.snapshot.agent(id).cloned()
            {
                self.tell_stalled(&mut state, &agent, detail);
            }
            self.changed.wait(&mut state);
        }
    }

    /// Saves the entries that it receives, until there are no more. In
    /// batches: an agent may write thousands of lines at once.
    fn write_transcript(&self, id: &str, entries: Receiver<Entry>) {
        let mut seq = 0;
        let mut doing = None;
        let mut shown = Instant::now();
        loop {
            let first = match doing {
                None => entries.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(_) => {
                    entries.recv_timeout((shown + DOING_TIME).saturating_duration_since(Instant::now()))
                }
            };
            let mut batch = match first {
                Ok(first) => vec![first],
                Err(RecvTimeoutError::Timeout) => vec![],
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let until = Instant::now() + BATCH_TIME;
            let mut size = 0;
            while let Some(last) = batch.last() {
                size += length(&last.what);
                if batch.len() >= BATCH_ENTRIES || size >= TEXT_MAX {
                    break;
                }
                match entries.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(entry) => batch.push(entry),
                    Err(_) => break,
                }
            }
            if !batch.is_empty() {
                match self.store.add_entries(id, seq, &batch) {
                    Ok(()) => seq += batch.len() as u64,
                    Err(e) => log!("transcript of {id}: {e:#}"),
                }
            }
            doing = batch.iter().rev().find_map(|entry| action(&entry.what)).or(doing);
            let mut state = self.state();
            if doing.is_some() && shown.elapsed() >= DOING_TIME {
                shown = Instant::now();
                let doing = doing.take();
                self.update_agent(&mut state, id, |agent| {
                    if agent.status == AgentStatus::Running {
                        agent.doing = doing;
                    }
                });
            }
            if let Some(work) = state.work.get_mut(id) {
                work.written = seq;
            }
            self.changed.notify_all();
        }
    }

    /// Waits until the transcript has more than `seen` entries, or `gone`.
    /// False if there will be no more.
    pub(crate) fn wait_entries(&self, id: &str, seen: u64, gone: &AtomicBool) -> bool {
        let mut state = self.state();
        while let Some(work) = state.work.get(id) {
            if work.written > seen || gone.load(Ordering::Relaxed) {
                return true;
            }
            self.changed.wait(&mut state);
        }
        false
    }

    /// The end of its work.
    fn finish_agent(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        status: AgentStatus,
        answer: Option<&str>,
    ) {
        let Some(agent) = state.snapshot.agent(id) else { return };
        let stint = state.work.get_mut(id).map(Work::take_stint).unwrap_or_default();
        let row = self.run_row(agent, stint);
        let agent = Agent {
            status,
            doing: None,
            stalled_at: None,
            background: vec![],
            waits: false,
            ended_at: Some(now()),
            // What the run used is already shown: only its unknown cost is new.
            usage: agent.usage + unknown_run(&row),
            ..agent.clone()
        };
        if let Err(e) = self.store.end_agent(&agent, answer, &row) {
            log!("saving agent {id}: {e:#}");
        }
        let data = json!({"agent": id, "status": agent.status});
        self.record(agent.project, agent.session.as_deref(), "agent.end", data);
        state.work.remove(id);
        self.close_questions(state, |q| q.agent.as_deref() == Some(id));
        self.publish(state, Change::Agent(Box::new(agent.clone())));
        self.tell_end(state, &agent, answer);

        let agents = &state.snapshot.agents;
        let mut ended: Vec<_> = agents.iter().filter_map(|a| Some((a.ended_at?, a.id.clone()))).collect();
        ended.sort();
        for (_, id) in ended.into_iter().rev().skip(KEPT_AGENTS) {
            self.publish(state, Change::AgentRemoved(id));
        }
    }

    /// Those that worked when the last core stopped without ending them.
    pub(crate) fn interrupt_agents(self: &Arc<Self>) {
        let mut state = self.state();
        let active: Vec<_> =
            state.snapshot.agents.iter().filter(|a| a.active()).map(|a| a.id.clone()).collect();
        for id in active {
            self.finish_agent(&mut state, &id, AgentStatus::Interrupted, None);
        }
    }

    pub(crate) fn stop_agent(&self, id: &str) -> Result<()> {
        self.order(id, None, Order::Stop)
    }

    /// The same for an agent that the user saw stalled, and only while it is.
    pub(crate) fn stop_stalled(&self, id: &str, stalled_at: Millis) -> Result<()> {
        self.order(id, Some(stalled_at), Order::Stop)
    }

    /// With `stalled_at`, only while it is stalled since then.
    pub(crate) fn switch_agent(
        &self,
        id: &str,
        choice: AgentChoice,
        stalled_at: Option<Millis>,
    ) -> Result<()> {
        let choice = clean(choice);
        let registry = self.registry()?;
        registry.check(choice.backend.as_deref().unwrap_or(CLAUDE), choice.effort.as_deref())?;
        self.order(id, stalled_at, Order::Switch(choice, registry))
    }

    fn order(&self, id: &str, stalled_at: Option<Millis>, order: Order) -> Result<()> {
        self.existing_agent(id)?;
        let mut state = self.state();
        if stalled_at.is_some() {
            let now = state.snapshot.agent(id).and_then(|agent| agent.stalled_at);
            let ordered = state.work.get(id).is_some_and(|work| work.order.is_some());
            ensure!(
                now == stalled_at && !ordered,
                "agent {id} is not stopped there any more: nothing was done"
            );
        }
        let work = state.work.get_mut(id).with_context(|| format!("agent {id} is not working any more"))?;
        let stopping = matches!(work.order, Some(Order::Stop));
        ensure!(!stopping || matches!(order, Order::Stop), "agent {id} is being stopped");
        work.order = Some(order);
        work.cancel.cancel();
        self.changed.notify_all();
        Ok(())
    }

    pub(crate) fn remove_agent(&self, id: &str) -> Result<()> {
        let mut state = self.state();
        ensure!(!state.work.contains_key(id), "agent {id} is working: stop it first");
        ensure!(self.store.delete_agent(id)?, "there is no agent {id}");
        if state.snapshot.agent(id).is_some() {
            self.publish(&mut state, Change::AgentRemoved(id.to_owned()));
        }
        Ok(())
    }

    pub(crate) fn backends(&self) -> Result<Vec<BackendInfo>> {
        let specs = self.store.backends()?;
        let info = |info: bc_agents::Info| BackendInfo {
            spec: specs.get(&info.name).cloned(),
            name: info.name,
            models: info.models,
            default_model: info.default_model,
            efforts: info.efforts,
            default_effort: info.default_effort,
        };
        Ok(self.registry()?.infos().into_iter().map(info).collect())
    }

    /// Agents that already run keep the backends that they started with.
    pub(crate) fn set_backend(&self, name: &str, spec: Option<Value>) -> Result<()> {
        validate_name(name)?;
        // Nobody else changes them meanwhile.
        let state = self.state();
        if spec.is_none() {
            check_backend_free(&state, name, &state.snapshot.settings)?;
        }
        let mut specs = self.store.backends()?;
        let spec = match spec {
            None => {
                ensure!(specs.remove(name).is_some(), "there is no backend \"{name}\"");
                None
            }
            Some(Value::String(preset)) => {
                let mut presets = presets();
                let Some(spec) = presets.remove(preset.as_str()) else {
                    let names: Vec<_> = presets.into_keys().collect();
                    bail!("there is no preset \"{preset}\" (available: {})", names.join(", "));
                };
                Some(serde_json::to_value(spec)?)
            }
            Some(spec) => Some(spec),
        };
        if let Some(spec) = &spec {
            specs.insert(name.to_owned(), spec.clone());
        }
        let specs = parse(specs)?;
        if spec.is_none()
            && let Some((user, _)) = specs.iter().find(|(_, spec)| spec.fallback.iter().any(|f| f == name))
        {
            bail!("backend {user} uses {name} as a fallback: change that first");
        }
        Registry::new(specs)?;
        self.store.set_backend(name, spec.as_ref())
    }

    pub(crate) fn registry(&self) -> Result<Registry> {
        let specs = parse(self.store.backends()?)?;
        Ok(Registry::new(specs)?.with_claude(self.config.claude.clone()))
    }

    pub(crate) fn prompts(&self) -> Prompts {
        // Without them there are the defaults.
        let overrides = self.store.prompt_overrides().inspect_err(|e| log!("reading the prompts: {e:#}"));
        Prompts::new(overrides.unwrap_or_default())
    }

    /// Everything that an agent gets: unlike a terminal, it inherits nothing.
    pub(crate) fn agent_env(&self) -> Vec<(String, String)> {
        let bc = self.config.bc.parent().unwrap_or(&self.config.home);
        let env = self.session_env();
        if !env.is_empty() {
            return env::with_path(env, bc);
        }
        let ours =
            std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        env::with_path(&ours.collect::<Vec<_>>(), bc)
    }
}

pub(crate) fn parse(specs: BTreeMap<String, Value>) -> Result<BTreeMap<String, ExecSpec>> {
    let parse = |(name, spec)| {
        let spec = serde_json::from_value(spec).with_context(|| format!("backend {name}"))?;
        Ok((name, spec))
    };
    specs.into_iter().map(parse).collect()
}

/// Something empty was not chosen.
fn clean(choice: AgentChoice) -> AgentChoice {
    let clean = |text: Option<String>| text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    AgentChoice { backend: clean(choice.backend), model: clean(choice.model), effort: clean(choice.effort) }
}

/// What an agent is doing, if this says it.
fn action(what: &What) -> Option<String> {
    let text = match what {
        What::Tool { name, summary, .. } if summary.is_empty() => name.clone(),
        What::Tool { name, summary, .. } => format!("{name}: {summary}"),
        What::Phase { text } => text.clone(),
        _ => return None,
    };
    Some(clip(text.lines().next()?, 120))
}

fn length(what: &What) -> usize {
    match what {
        What::Tool { input, .. } => input.len(),
        What::Note { text } | What::Phase { text } | What::Brief { text, .. } => text.len(),
        What::Text { text } | What::Output { text } => text.len(),
        What::ToolResult { output, .. } => output.len(),
    }
}

fn shortened(mut entry: Entry) -> Entry {
    if let What::Note { text } | What::Brief { text, .. } | What::Text { text } | What::Output { text } =
        &mut entry.what
        && text.len() > TEXT_MAX
    {
        text.truncate(text.floor_char_boundary(TEXT_MAX));
        text.push_str("\n…");
    }
    entry
}

/// What still needs a backend that is to go: the memory, a workflow, or an agent
/// that is running with it. Says what, and what to do first.
pub(crate) fn check_backend_free(state: &State, name: &str, settings: &Settings) -> Result<()> {
    needed_by(settings, name)?;
    if let Some(project) = state.snapshot.projects.iter().find(|p| config_uses(&p.config, name)) {
        bail!("project {} uses {name} in its workflow: change that first", project.name);
    }
    if let Some(agent) = state.snapshot.agents.iter().find(|a| a.active() && a.backend == name) {
        bail!("agent {} runs with {name}: stop it first", agent.id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(id: &str, at: Millis, ended: Option<Millis>, background: bool) -> ToolCall {
        ToolCall { id: id.into(), name: "Bash".into(), input: format!("run {id}"), at, ended, background }
    }

    #[test]
    fn who_takes_over_waits_as_it_is_set_now() {
        let mut request = bc_agents::Request::new(Role::default(), "B", "/");
        request.idle_timeout = Some(Duration::from_secs(60));
        let choice = AgentChoice { backend: Some("other".into()), ..AgentChoice::default() };
        take_over(&mut request, choice, None);
        assert_eq!((request.backend.as_deref(), request.idle_timeout), (Some("other"), None));
    }

    #[test]
    fn the_command_to_stop_is_one_that_runs() {
        let read = ToolCall { name: "Read".into(), ..bash("r", 100_000, None, false) };
        let tools = [bash("a", 90_000, Some(99_900), false), bash("b", 100_000, None, false), read];
        for tool in [None, Some("b")] {
            let (call, alone) =
                call_to_stop(&tools, &[], tool).unwrap().expect("it runs, with a read beside it");
            assert_eq!((&*call.id, alone), ("b", true));
        }
        assert!(call_to_stop(&tools, &[], Some("a")).unwrap().is_none(), "it ended");
        assert!(call_to_stop(&tools[..1], &[], None).unwrap().is_none());
        assert!(call_to_stop(&tools, &[], Some("r")).is_err(), "it is not a command");
        assert!(call_to_stop(&tools, &[], Some("x")).is_err());
        // In the background, it runs after its answer.
        let (call, alone) = call_to_stop(&tools[..1], &["a"], None).unwrap().unwrap();
        assert_eq!((&*call.id, alone), ("a", true));
    }

    #[test]
    fn a_command_beside_others_is_told_apart_only_by_its_text() {
        let both = [bash("a", 100_000, None, false), bash("b", 100_000, None, false)];
        assert!(!call_to_stop(&both, &[], Some("b")).unwrap().unwrap().1);
        let which = call_to_stop(&both, &[], None).err().unwrap().to_string();
        assert!(which.contains("a  run a") && which.contains("b  run b"), "{which}");
        let twins = [bash("a", 1, None, false), ToolCall { id: "c".into(), ..bash("a", 1, None, false) }];
        assert!(call_to_stop(&twins, &[], Some("c")).is_err());
        let left = |ended| [bash("a", 90_000, Some(ended), true), bash("b", 100_000, None, false)];
        assert!(!call_to_stop(&left(99_000), &[], Some("b")).unwrap().unwrap().1, "it may still run");
        assert!(call_to_stop(&left(91_000), &[], Some("b")).unwrap().unwrap().1, "an old one is told apart");
        assert!(!call_to_stop(&left(91_000), &["a"], Some("b")).unwrap().unwrap().1);
    }

    #[test]
    fn what_an_agent_is_doing() {
        let tool = |name: &str, summary: &str| {
            let (name, summary) = (name.into(), summary.into());
            action(&What::Tool { id: "".into(), name, summary, input: "long".into() })
        };
        assert_eq!(tool("Bash", "cargo test").as_deref(), Some("Bash: cargo test"));
        assert_eq!(tool("TodoWrite", "").as_deref(), Some("TodoWrite"));
        assert_eq!(tool("Bash", &"ñ".repeat(500)).unwrap().chars().count(), 120);
        assert_eq!(action(&What::Phase { text: "check\nx".into() }).as_deref(), Some("check"));
        assert_eq!(action(&What::Text { text: "hello".into() }), None);
    }

    #[test]
    fn long_texts_are_cut() {
        let entry = |text: String| shortened(Entry { at: 1, what: What::Output { text } });
        assert_eq!(entry("short".into()), Entry { at: 1, what: What::Output { text: "short".into() } });
        let cut = entry(format!("a{}", "ñ".repeat(TEXT_MAX)));
        assert!(length(&cut.what) <= TEXT_MAX + 4);
    }
}
