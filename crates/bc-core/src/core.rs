use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::Shutdown;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bc_proto::{
    Agent, AgentId, AgentMessage, Change, Event, FlowId, PlanId, Project, ProjectId, QuestionId, Session,
    SessionId, Snapshot, Stage, UnixStream, now,
};
use bc_store::Store;
use bc_term::{Palette, Terminal};
use parking_lot::{Condvar, Mutex, MutexGuard};

use crate::agents::{KEPT_AGENTS, Work};
use crate::flow::FlowState;
use crate::git::Base;
use crate::memory::{Answers, Extractions};
use crate::messages::Typed;
use crate::permission::Queue;
use crate::plans::PlanState;
use crate::{Config, env, log};

/// Changes that a client can be behind before it is dropped. It subscribes
/// again and gets a new snapshot.
const EVENT_QUEUE: usize = 1024;

/// Whole turns that a listener may fall behind by. It is dropped after that,
/// as with [`EVENT_QUEUE`].
const TURN_QUEUE: usize = 64;

/// The setting that says that terminals are light.
const LIGHT: &str = "terminal.light";

pub struct Core {
    pub config: Config,
    pub(crate) store: Store,
    /// Locked before any terminal's screen, never while holding one.
    state: Mutex<State>,
    /// Signaled when anything that a thread waits for changes.
    pub(crate) changed: Condvar,
    /// Held while commits are made.
    pub(crate) committing: Mutex<()>,
    env: OnceLock<Vec<(String, String)>>,
    /// The telemetry receiver, if it could start.
    pub(crate) telemetry: OnceLock<Option<crate::otel::Receiver>>,
    pub(crate) answers: Answers,
    pub(crate) extractions: Extractions,
    /// Held while something is read for its memories.
    pub(crate) remembering: Mutex<()>,
    /// The Telegram remote control: its token, pairing and bot.
    pub(crate) telegram: crate::telegram::Service,
}

struct Subscriber {
    /// `None` is the end: its client left, or the core is stopping.
    events: SyncSender<Option<Event>>,
    /// The client's connection. A listener inside the core has none.
    stream: Option<UnixStream>,
}

impl Subscriber {
    /// False if it is gone. One that does not keep up is disconnected, so that
    /// its client notices and starts over with a new snapshot.
    fn send(&self, event: Option<Event>) -> bool {
        let sent = self.events.try_send(event).is_ok();
        if !sent && let Some(stream) = &self.stream {
            // Also ends a write that is waiting for the client.
            let _ = stream.shutdown(Shutdown::Both);
        }
        sent
    }
}

/// Tells the listeners of turns. Never blocks: one that is full is dropped.
pub(crate) fn publish_turn(state: &mut State, turn: EndedTurn) {
    state.turns.retain(|listener| match listener.try_send(turn.clone()) {
        Ok(()) => true,
        Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
    });
}

/// A turn that Claude Code ended, as the Telegram remote control needs it: the
/// whole answer, not the part that `Live.message` keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EndedTurn {
    pub session: SessionId,
    /// What began the turn, as the user typed it, if the core saw it.
    pub prompt: Option<String>,
    /// The whole answer, in Markdown. It can be empty.
    pub text: String,
}

pub(crate) struct State {
    pub snapshot: Snapshot,
    subscribers: Vec<Subscriber>,
    /// Processes of this core, also those that ended recently.
    pub processes: HashMap<String, Process>,
    /// Of every agent whose work is not over.
    pub work: HashMap<AgentId, Work>,
    /// The flow of each session and stage of a plan that has one: `snapshot`
    /// shows them.
    pub flows: BTreeMap<FlowId, FlowState>,
    /// The same with the plans.
    pub plans: BTreeMap<PlanId, PlanState>,
    /// The messages between sessions and agents that nobody read, oldest first.
    pub mail: Vec<AgentMessage>,
    /// The sessions with a thread that types their messages.
    pub delivering: HashSet<SessionId>,
    /// What only one thread does at a time.
    pub busy: HashSet<String>,
    /// The user's repositories that a command of a stage mentions, as they
    /// were before it. By who runs it.
    pub outside: HashMap<String, Vec<(PathBuf, Base)>>,
    /// Questions about what an agent wants to do, and whether the user allowed it.
    pub approvals: HashMap<QuestionId, bool>,
    /// Never one that an earlier core used: see [`bc_proto::Request::Hook`].
    pub next_run: u64,
    /// Never one that an earlier core used, nor another dialog of this one:
    /// see [`bc_proto::Permission::id`]. It fits in a JSON number.
    pub next_permission: u64,
    /// Listeners of the turns that end. Dropped when they fall behind.
    turns: Vec<SyncSender<EndedTurn>>,
    clients: usize,
    /// Processes that end from now on were not ended by the user.
    pub closing: bool,
    /// The colors of terminals.
    pub palette: Palette,
    /// What the usage needs that is not saved.
    pub usage: crate::usage::Tracker,
    stop: bool,
}

impl State {
    fn new(
        snapshot: Snapshot,
        flows: BTreeMap<FlowId, FlowState>,
        plans: BTreeMap<PlanId, PlanState>,
        palette: Palette,
    ) -> Self {
        Self {
            snapshot,
            subscribers: vec![],
            processes: HashMap::new(),
            work: HashMap::new(),
            flows,
            plans,
            mail: vec![],
            delivering: HashSet::new(),
            busy: HashSet::new(),
            outside: HashMap::new(),
            approvals: HashMap::new(),
            next_run: now() as u64,
            next_permission: now() as u64,
            turns: vec![],
            clients: 0,
            closing: false,
            palette,
            usage: Default::default(),
            stop: false,
        }
    }

    /// Whether what `run` says is about the process that the session has now.
    pub fn is_current(&self, session: &str, run: Option<u64>) -> bool {
        run.is_none_or(|run| self.processes.get(session).is_some_and(|p| p.run == run))
    }

    /// Whether something is still at work: a session that runs, an agent, a
    /// flow or a plan. Checked on every change, so it stays cheap.
    pub(crate) fn has_work(&self) -> bool {
        let going =
            |stage| matches!(stage, Stage::Checking | Stage::Drafting | Stage::Committing | Stage::Clearing);
        self.snapshot.sessions.iter().any(Session::running)
            || !self.work.is_empty()
            || self.snapshot.flows.iter().any(|flow| going(flow.stage))
            || Core::plans_at_work(self)
    }

    /// Whether the core is stopping or closing, so that its threads end.
    pub(crate) fn stopping(&self) -> bool {
        self.stop || self.closing
    }
}

pub(crate) struct Process {
    pub terminal: Arc<Terminal>,
    /// Tells this process from earlier ones of the same session.
    pub run: u64,
    /// Prompts that Claude Code said it received.
    pub prompts: u64,
    /// The same, with the commands that it took.
    pub taken: u64,
    /// Whether any hook ran.
    pub hooked: bool,
    pub permissions: Queue,
    /// The memories that its conversation was given.
    pub remembered: BTreeSet<i64>,
    /// Whether the user or a plan asked it to end.
    pub told_to_end: bool,
    /// What the last prompt that Claude Code received said, if it said.
    pub prompt: Option<String>,
    /// The directory that the last hook said. Not kept anywhere else: a
    /// session that moved into a worktree is opened beside there.
    pub cwd: Option<PathBuf>,
    /// Messages of agents that were typed in it and did not arrive yet.
    pub typed: Option<Typed>,
}

/// Counts as a client while it exists.
pub(crate) struct Presence(Arc<Core>);

impl Drop for Presence {
    fn drop(&mut self) {
        self.0.state.lock().clients -= 1;
        self.0.changed.notify_all();
    }
}

impl Core {
    pub fn open(config: Config) -> Result<Arc<Self>> {
        let store = Store::open(&config.home.join("bc.db"))?;
        let settings = crate::settings::load(&store)?;
        crate::settings::retain(&store, &settings);
        let mut flows = BTreeMap::new();
        for (session, saved) in store.flows()? {
            // One that is damaged must not keep the others from working.
            match serde_json::from_value::<FlowState>(saved) {
                Ok(flow) => drop(flows.insert(session, flow)),
                Err(e) => log!("the flow of session {session} is damaged: {e}"),
            }
        }
        let plans = Self::load_plans(&store, &mut flows)?;
        let mut snapshot = Snapshot {
            seq: 0,
            projects: store.projects()?,
            sessions: store.sessions()?,
            agents: store.agents(KEPT_AGENTS)?,
            questions: store.pending_questions()?,
            tasks: store.tasks()?,
            flows: flows.values().map(|flow| flow.flow().clone()).collect(),
            plans: plans.values().map(|plan| plan.plan.clone()).collect(),
            memory: store.memory_counts()?,
            settings,
            telegram: Default::default(),
        };
        Self::restore_usage(&store, &mut snapshot)?;
        let palette = if store.setting(LIGHT)? == Some(true.into()) { Palette::LIGHT } else { Palette::DARK };
        let mut state = State::new(snapshot, flows, plans, palette);
        state.mail = store.unread_messages()?;
        let core = Arc::new(Self {
            config,
            store,
            state: Mutex::new(state),
            changed: Condvar::new(),
            committing: Mutex::new(()),
            env: OnceLock::new(),
            telemetry: OnceLock::new(),
            answers: Answers::default(),
            extractions: Extractions::default(),
            remembering: Mutex::new(()),
            telegram: Default::default(),
        });
        // Takes as long as the user's shell takes to start.
        let c = Arc::clone(&core);
        thread::spawn(move || {
            c.session_env();
        });
        crate::settings::spawn_retention(&core);
        core.note_old_files();
        Ok(core)
    }

    pub(crate) fn session_env(&self) -> &[(String, String)] {
        self.env.get_or_init(|| match &self.config.env {
            Some(env) => env.clone(),
            None => env::login_env(&self.config.shell),
        })
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state().snapshot.clone()
    }

    /// The state now, and every change after it.
    /// `stream` is where they go: it is closed if its client does not keep up.
    pub(crate) fn subscribe(
        &self,
        stream: UnixStream,
    ) -> (Snapshot, SyncSender<Option<Event>>, Receiver<Option<Event>>) {
        self.join(Some(stream))
    }

    /// The same for someone inside the core. It gets [`None`] when the core
    /// stops. If it falls behind, the receiver disconnects: it calls this again.
    /// The change to a session is always published before any turn that
    /// [`Self::turns`] reports for it, both under the state lock.
    pub(crate) fn listen(&self) -> (Snapshot, Receiver<Option<Event>>) {
        let (snapshot, _, events) = self.join(None);
        (snapshot, events)
    }

    fn join(
        &self,
        stream: Option<UnixStream>,
    ) -> (Snapshot, SyncSender<Option<Event>>, Receiver<Option<Event>>) {
        let (tx, rx) = sync_channel(EVENT_QUEUE);
        let mut state = self.state();
        state.subscribers.push(Subscriber { events: tx.clone(), stream });
        (state.snapshot.clone(), tx, rx)
    }

    /// The turns that end from now on. Each comes after the change of its
    /// session to waiting (see [`Self::listen`]). A listener that falls behind
    /// is dropped: its receiver disconnects and it calls this again.
    pub(crate) fn turns(&self) -> Receiver<EndedTurn> {
        let (tx, rx) = sync_channel(TURN_QUEUE);
        self.state().turns.push(tx);
        rx
    }

    pub(crate) fn set_colors(&self, dark: bool) -> Result<()> {
        let mut state = self.state();
        self.store.set_setting(LIGHT, Some(&(!dark).into()))?;
        state.palette = if dark { Palette::DARK } else { Palette::LIGHT };
        for process in state.processes.values() {
            process.terminal.set_palette(state.palette.clone());
        }
        Ok(())
    }

    pub(crate) fn publish(&self, state: &mut State, change: Change) {
        let event = Event { seq: state.snapshot.seq + 1, change };
        state.snapshot.apply(event.clone());
        state.subscribers.retain(|s| s.send(Some(event.clone())));
        self.changed.notify_all();
    }

    pub(crate) fn publish_project(&self, state: &mut State, project: Project) -> Project {
        self.publish(state, Change::Project(project.clone()));
        project
    }

    /// Changes a session, saves what is not momentary, and tells the clients.
    /// Does nothing if it no longer exists.
    pub(crate) fn update(&self, state: &mut State, id: &str, change: impl FnOnce(&mut Session)) {
        let Some(old) = state.snapshot.session(id) else { return };
        let mut new = old.clone();
        change(&mut new);
        if new == *old {
            return;
        }
        let momentary = Session { live: old.live.clone(), ..new.clone() } == *old;
        if !momentary && let Err(e) = self.store.save_session(&new) {
            log!("saving session {id}: {e:#}");
        }
        self.publish(state, Change::Session(Box::new(new)));
    }

    /// The same for an agent.
    pub(crate) fn update_agent(&self, state: &mut State, id: &str, change: impl FnOnce(&mut Agent)) {
        let Some(old) = state.snapshot.agent(id) else { return };
        let mut new = old.clone();
        change(&mut new);
        if new == *old {
            return;
        }
        let momentary = Agent { doing: old.doing.clone(), ..new.clone() } == *old;
        if !momentary && let Err(e) = self.store.save_agent(&new, None) {
            log!("saving agent {id}: {e:#}");
        }
        self.publish(state, Change::Agent(Box::new(new)));
    }

    /// Adds to the activity log. Never fails what it is about.
    pub(crate) fn record(
        &self,
        project: ProjectId,
        session: Option<&str>,
        kind: &str,
        data: serde_json::Value,
    ) {
        if let Err(e) = self.store.add_event(Some(project), session, kind, &data) {
            log!("activity log: {e:#}");
        }
    }

    /// Ends the streams of changes.
    pub(crate) fn drop_subscribers(&self, state: &mut State) {
        for subscriber in state.subscribers.drain(..) {
            subscriber.send(None);
        }
    }

    pub(crate) fn enter(self: &Arc<Self>) -> Presence {
        self.state().clients += 1;
        Presence(Arc::clone(self))
    }

    pub(crate) fn stop(&self) {
        self.state().stop = true;
        self.changed.notify_all();
    }

    /// Returns when told to stop, or after being useless for a while.
    pub(crate) fn wait_until_done(&self, idle_exit: Duration) {
        let mut state = self.state();
        let mut idle_since: Option<Instant> = None;
        while !state.stop {
            if state.clients > 0 || state.has_work() {
                idle_since = None;
                self.changed.wait(&mut state);
                continue;
            }
            let since = *idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= idle_exit {
                return;
            }
            self.changed.wait_until(&mut state, since + idle_exit);
        }
    }

    pub(crate) fn canonical(path: &std::path::Path) -> Result<PathBuf> {
        let path = path.canonicalize().with_context(|| format!("{} does not exist", path.display()))?;
        anyhow::ensure!(path.is_dir(), "{} is not a directory", path.display());
        Ok(path)
    }
}
