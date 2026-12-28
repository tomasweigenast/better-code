use std::collections::BTreeSet;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::read_guard;
use bc_domain::remote::{self, Line};
use bc_proto::{
    Activity, Agent, Change, FolderId, HookOutput, Live, Millis, Permission, PermissionAnswer, Place,
    PlanRef, Project, Question, Session, SessionKind, SessionStatus, Size, StartSession, Usage, now,
};
use bc_telegram::Command;
use bc_term::{Event as TermEvent, GridSize, Spawn, Terminal};
use parking_lot::MutexGuard;
use serde_json::{Value, json};

use crate::agents::Work;
use crate::core::{EndedTurn, Process, State, publish_turn};
use crate::memory::starting_work;
use crate::messages::Reader;
use crate::permission::Queue;
use crate::{Core, claude, env, live, log};

const SCROLLBACK: usize = 10_000;

/// Ended sessions whose last screen is kept in memory.
const KEPT_SCREENS: usize = 10;

/// How long a process has to end by itself before it is forced to.
const KILL_AFTER: Duration = Duration::from_secs(3);

/// Claude Code misses Enter if it comes while it is busy starting up.
const SUBMIT_RETRY: Duration = Duration::from_millis(1500);
const SUBMIT_TRIES: usize = 4;

/// What Claude Code gets when the user presses Escape.
const ESCAPE: &[u8] = b"\x1b";
/// Characters of what the user wants kept when a conversation is compacted.
const COMPACT_MAX: usize = 1000;
/// How long Claude Code can take to say that there is nothing to compact.
const COMPACT_WATCH: Duration = Duration::from_secs(10);

pub(crate) fn grid(s: Size) -> GridSize {
    let ok = Size::default();
    GridSize {
        cols: if s.cols == 0 { ok.cols } else { s.cols },
        rows: if s.rows == 0 { ok.rows } else { s.rows },
        cell_width: s.cell_width,
        cell_height: s.cell_height,
    }
}

fn new_id(mut taken: impl FnMut(&str) -> bool) -> String {
    // Without characters that look alike.
    const DIGITS: &[u8; 32] = b"23456789abcdefghijkmnpqrstuvwxyz";
    loop {
        let bytes = uuid::Uuid::new_v4().into_bytes();
        let id: String = bytes[..4].iter().map(|b| DIGITS[*b as usize % 32] as char).collect();
        if !taken(&id) {
            return id;
        }
    }
}

/// What a session needs to start.
pub(crate) struct NewSession {
    pub project: Project,
    pub folder: FolderId,
    pub cwd: PathBuf,
    pub kind: SessionKind,
    pub name: Option<String>,
    /// The stage that it does.
    pub plan: Option<PlanRef>,
    pub args: Vec<String>,
    pub size: Size,
}

impl Core {
    pub(crate) fn start_session(self: &Arc<Self>, start: StartSession) -> Result<Session> {
        let StartSession { place, kind, name, args, size, beside } = start;
        // Read under the lock; git is run after it is released.
        let near = beside.as_deref().and_then(|id| self.near(id));
        let (project, folder, cwd) = match (near, place) {
            (Some((session, last)), _) => {
                let project = self.store.project(session.project)?;
                let cwd = self.beside_directory(&session, last, &project);
                let cwd = if cwd.is_dir() { cwd } else { Self::folder_path(&project, session.folder)? };
                (project, session.folder, Self::canonical(&cwd)?)
            }
            (None, Place::Folder(id)) => {
                let project = self.store.folder_project(id)?;
                let folder = project.folders.iter().find(|f| f.id == id).context("the folder was removed")?;
                let cwd = Self::canonical(&folder.path)?;
                (project, id, cwd)
            }
            (None, Place::Directory(dir)) => {
                let (project, folder) = self.resolve(&dir, None)?;
                (project, folder, Self::canonical(&dir)?)
            }
        };
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self.open_session(NewSession { project, folder, cwd, kind, name, plan: None, args, size })
    }

    /// A session that is known, with the directory its last hook said, if any.
    fn near(&self, id: &str) -> Option<(Session, Option<PathBuf>)> {
        let state = self.state();
        let session = find(&state, id).ok()?;
        let last = state.processes.get(id).and_then(|process| process.cwd.clone());
        Some((session, last))
    }

    /// Where a shell beside `session` starts: where the session works now.
    /// Only a Claude session that moved into a linked worktree of the project
    /// moves with it. Git is run here, so not with the state lock.
    fn beside_directory(&self, session: &Session, last: Option<PathBuf>, project: &Project) -> PathBuf {
        let moved = last
            .filter(|last| session.kind == SessionKind::Claude && session.plan.is_none() && last.is_dir());
        if let Some(moved) = moved.and_then(|last| self.worktree_beside(session, &last, project)) {
            return moved;
        }
        session.cwd.clone()
    }

    /// The directory of `last` in the linked worktree it is in, if that is a
    /// worktree of a repository of the project. The subfolder of `session`
    /// in its repository is kept, if it exists there.
    fn worktree_beside(&self, session: &Session, last: &Path, project: &Project) -> Option<PathBuf> {
        if last == session.cwd {
            return None;
        }
        let root = crate::projects::repo_root(last)?.canonicalize().ok()?;
        let git = self.git();
        let linked = crate::git::repos(project).iter().any(|repo| {
            let trees = git.worktrees(&repo.root).unwrap_or_default();
            trees.iter().skip(1).any(|tree| tree.path.canonicalize().ok().as_ref() == Some(&root))
        });
        if !linked {
            return None;
        }
        let own = crate::projects::repo_root(&session.cwd)?.canonicalize().ok()?;
        let inside = session.cwd.strip_prefix(&own).ok()?;
        let target = root.join(inside);
        Some(if target.is_dir() { target } else { root })
    }

    /// The path of a folder of the project, which `canonical` then checks.
    fn folder_path(project: &Project, folder: FolderId) -> Result<PathBuf> {
        let folder = project.folders.iter().find(|f| f.id == folder).context("the folder was removed")?;
        Ok(folder.path.clone())
    }

    pub(crate) fn open_session(self: &Arc<Self>, new: NewSession) -> Result<Session> {
        let NewSession { project, folder, cwd, kind, name, plan, args, size } = new;
        let mut session = Session {
            id: String::new(),
            project: project.id,
            folder,
            kind,
            name,
            title: None,
            cwd,
            status: SessionStatus::Running,
            claude_id: None,
            plan,
            usage: Usage::default(),
            started_at: now(),
            ended_at: None,
            live: Live { since: now(), ..Live::default() },
        };
        // Otherwise the SessionStart hook tells which one it is.
        if kind == SessionKind::Claude && !claude::chooses_conversation(&args) {
            session.claude_id = Some(uuid::Uuid::new_v4().to_string());
        }
        self.session_env(); // may take a while: not with the lock
        let mut state = self.state();
        session.id = self.free_id(&state);
        self.launch(&mut state, &project, &session, &args, size)?;
        if let Err(e) = self.store.save_session(&session) {
            state.processes.remove(&session.id); // ends it
            return Err(e);
        }
        self.publish(&mut state, Change::Session(Box::new(session.clone())));
        drop(state);
        self.record(
            session.project,
            Some(&session.id),
            "session.start",
            json!({"kind": session.kind, "cwd": session.cwd}),
        );
        Ok(session)
    }

    /// Runs again a session that ended.
    pub(crate) fn resume_session(self: &Arc<Self>, id: &str, size: Size) -> Result<Session> {
        self.session_env();
        let mut state = self.state();
        let old = find(&state, id)?;
        ensure!(!old.running(), "session {id} is already running");
        let project = self.store.project(old.project)?;
        let session = Session {
            status: SessionStatus::Running,
            title: None,
            started_at: now(),
            ended_at: None,
            live: Live { since: now(), ..Live::default() },
            ..old
        };
        self.launch(&mut state, &project, &session, &[], size)?;
        self.update(&mut state, id, |s| *s = session.clone());
        drop(state);
        self.record(session.project, Some(&session.id), "session.resume", Value::Null);
        Ok(session)
    }

    /// Starts the process of a session.
    fn launch(
        self: &Arc<Self>,
        state: &mut State,
        project: &Project,
        session: &Session,
        args: &[String],
        size: Size,
    ) -> Result<()> {
        ensure!(!state.closing, "the core is stopping");
        let command = match session.kind {
            SessionKind::Claude => {
                let (mut args, others) = (args.to_vec(), self.other_directories(state, project, session)?);
                if let Some(plan) = &session.plan {
                    args.extend(self.stage_args(state, plan));
                }
                claude::command(&self.config, &others, session, &args)
            }
            SessionKind::Shell if args.is_empty() && cfg!(unix) => {
                vec![self.config.shell.clone(), "-l".into()]
            }
            SessionKind::Shell if args.is_empty() => vec![self.config.shell.clone()],
            SessionKind::Shell => args.to_vec(),
        };
        let run = state.next_run;
        state.next_run += 1;
        // Agents must find this bcode, not another one.
        let bc = self.config.bc.parent().unwrap_or(&self.config.home);
        let mut env = env::with_path(self.session_env(), bc);
        env.push(("BC_HOME".into(), self.config.home.to_string_lossy().into_owned()));
        env.push(("BC_SESSION".into(), session.id.clone()));
        env.push(("BC_RUN".into(), run.to_string()));
        // Only Claude Code reports what it uses; the agents tell it by their result.
        if session.kind == SessionKind::Claude
            && state.snapshot.settings.telemetry
            && let Some(endpoint) = self.telemetry_endpoint()
        {
            // The user's own telemetry, in the shell or in Claude Code's settings, stays theirs.
            let user: Vec<_> = self
                .session_env()
                .iter()
                .cloned()
                .chain(crate::otel::settings_env(&self.config.claude_dir, Path::new(&session.cwd)))
                .collect();
            env.extend(crate::otel::env(&user, &endpoint, &session.id, run));
        }

        let (core, id) = (Arc::downgrade(self), session.id.clone());
        let terminal = Terminal::spawn(
            Spawn {
                command,
                cwd: session.cwd.clone(),
                env,
                size: grid(size),
                palette: state.palette.clone(),
                scrollback: SCROLLBACK,
            },
            move |event| on_terminal_event(&core, &id, run, event),
        )?;
        let process = Process {
            terminal: Arc::new(terminal),
            run,
            prompts: 0,
            taken: 0,
            hooked: false,
            permissions: Queue::default(),
            remembered: BTreeSet::new(),
            told_to_end: false,
            prompt: None,
            cwd: None,
            typed: None,
        };
        state.processes.insert(session.id.clone(), process);
        if session.kind == SessionKind::Claude {
            let (core, id, wait) = (Arc::downgrade(self), session.id.clone(), self.config.silent_start);
            thread::spawn(move || {
                thread::sleep(wait);
                let Some(core) = core.upgrade() else { return };
                let mut state = core.state();
                if state.processes.get(&id).is_some_and(|p| p.run == run && !p.hooked) {
                    core.update(&mut state, &id, |s| {
                        if s.running() {
                            live::silent_start(&mut s.live, now());
                        }
                    });
                }
            });
        }
        Ok(())
    }

    /// What a session can use besides its own directory.
    fn other_directories(&self, state: &State, project: &Project, session: &Session) -> Result<Vec<PathBuf>> {
        match &session.plan {
            Some(plan) => Ok(state.folders(plan, project)?.besides(&session.cwd)),
            None => Ok(claude::other_folders(project, &session.cwd).into_iter().cloned().collect()),
        }
    }

    fn on_exit(self: &Arc<Self>, id: &str, run: u64, code: u32) {
        let mut state = self.state();
        // An earlier process of the session, or one that comes back later.
        if state.closing || state.processes.get(id).is_none_or(|p| p.run != run) {
            return;
        }
        let mut code = code;
        if let Some(process) = state.processes.get_mut(id) {
            process.permissions.clear();
            // It did what it was told: the code of the signal says nothing.
            if process.told_to_end {
                code = 0;
            }
        }
        self.update(&mut state, id, |s| {
            s.status = SessionStatus::Ended { code };
            s.ended_at = Some(now());
            s.live = Live { since: now(), ..Live::default() };
        });
        self.flow_session_ended(&mut state, id);
        // Its agents go on: the user sees them.
        self.close_questions(&mut state, |q| q.agent.is_none() && q.session.as_deref() == Some(id));
        let mut ended: Vec<_> = state
            .snapshot
            .sessions
            .iter()
            .filter(|s| !s.running() && state.processes.contains_key(&s.id))
            .map(|s| (s.ended_at, s.id.clone()))
            .collect();
        ended.sort();
        for (_, id) in ended.iter().rev().skip(KEPT_SCREENS) {
            state.processes.remove(id);
        }
        let session = state.snapshot.session(id).cloned();
        drop(state);
        if let Some(session) = session {
            self.remember_session(&session.id, None);
            self.record(session.project, Some(&session.id), "session.end", json!({"code": code}));
        }
    }

    /// Brings back what ran when the last core stopped.
    pub(crate) fn restore(self: &Arc<Self>) {
        self.interrupt_agents();
        for session in self.snapshot().sessions.into_iter().filter(Session::running) {
            let id = &session.id;
            self.update(&mut self.state(), id, |s| {
                s.status = SessionStatus::Interrupted;
                s.ended_at = Some(now());
            });
            if session.kind == SessionKind::Claude
                && let Err(e) = self.resume_session(id, Size::default())
            {
                log!("session {id} not resumed: {e:#}");
            }
        }
        // Those of sessions that are back may be waited for again.
        let mut state = self.state();
        let sessions = &state.snapshot.sessions;
        let running: Vec<_> = sessions.iter().filter(|s| s.running()).map(|s| s.id.clone()).collect();
        self.close_questions(&mut state, |q| {
            q.agent.is_some() || q.session.as_ref().is_some_and(|s| !running.contains(s))
        });
    }

    /// Ends every process, leaving the sessions as running for [`Self::restore`].
    /// Agents are interrupted.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closing = true;
        self.drop_subscribers(&mut state);
        state.work.values().for_each(Work::interrupt);
        self.changed.notify_all();
        let terminals: Vec<_> = state.processes.drain().map(|(_, p)| p.terminal).collect();
        drop(state);
        for terminal in &terminals {
            // To its clients, the session did not end: it will be back.
            terminal.stop_watchers();
            terminal.kill();
        }
        let end = Instant::now() + KILL_AFTER;
        for terminal in &terminals {
            while terminal.exit().is_none() && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
            force_kill(terminal);
        }
        let mut state = self.state();
        while !state.work.is_empty() && !self.changed.wait_until(&mut state, end).timed_out() {}
    }

    pub(crate) fn running_terminal(&self, id: &str) -> Result<Arc<Terminal>> {
        let state = self.state();
        ensure!(find(&state, id)?.running(), "session {id} is not running");
        state.processes.get(id).map(|p| p.terminal.clone()).context("the session has no terminal")
    }

    /// Also of a session that ended, while its last screen is kept.
    pub(crate) fn terminal(&self, id: &str) -> Result<Arc<Terminal>> {
        let state = self.state();
        find(&state, id)?;
        let process = state.processes.get(id);
        process
            .map(|p| p.terminal.clone())
            .with_context(|| format!("session {id} ended and its screen is gone"))
    }

    pub(crate) fn kill_session(&self, id: &str) -> Result<()> {
        let terminal = self.running_terminal(id)?;
        if let Some(process) = self.state().processes.get_mut(id) {
            process.told_to_end = true;
        }
        terminal.kill();
        thread::spawn(move || {
            thread::sleep(KILL_AFTER);
            force_kill(&terminal);
        });
        Ok(())
    }

    pub(crate) fn rename_session(&self, id: &str, name: Option<String>) -> Result<()> {
        let mut state = self.state();
        find(&state, id)?;
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self.update(&mut state, id, |s| s.name = name);
        Ok(())
    }

    pub(crate) fn remove_session(&self, id: &str) -> Result<()> {
        let mut state = self.state();
        ensure!(!find(&state, id)?.running(), "session {id} is running: end it first");
        self.store.delete_session(id)?;
        self.forget_session(&mut state, id);
        Ok(())
    }

    /// After it is gone from the store, with what still mentions it.
    pub(crate) fn forget_session(&self, state: &mut State, id: &str) {
        state.processes.remove(id);
        state.flows.remove(id);
        self.publish(state, Change::SessionRemoved(id.to_owned()));
        let agents = state.snapshot.agents.iter().filter(|a| a.session.as_deref() == Some(id));
        for agent in agents.cloned().collect::<Vec<_>>() {
            self.publish(state, Change::Agent(Box::new(Agent { session: None, ..agent })));
        }
        let questions = state.snapshot.questions.iter().filter(|q| q.session.as_deref() == Some(id));
        for question in questions.cloned().collect::<Vec<_>>() {
            self.publish(state, Change::Question(Question { session: None, ..question }));
        }
        // Any other can take the tasks that were for it.
        let task = state.snapshot.tasks.iter().find(|t| t.session.as_deref() == Some(id));
        if let Some(project) = task.map(|t| t.project)
            && let Err(e) = self.publish_queue(state, project)
        {
            log!("reading the queue: {e:#}");
        }
    }

    /// An id that no session or agent has.
    pub(crate) fn free_id(&self, state: &State) -> String {
        new_id(|id| {
            let agent = || self.store.agent(id).is_ok_and(|agent| agent.is_some());
            state.snapshot.session(id).is_some() || agent()
        })
    }

    pub(crate) fn send_text(self: &Arc<Self>, id: &str, text: &str, submit: bool) -> Result<()> {
        let terminal = self.running_terminal(id)?;
        let paste = terminal.lock().paste(text);
        terminal.write(paste);
        if !submit {
            return Ok(());
        }
        self.submit(self.state(), id, text.len())
    }

    /// Sends a message from the remote control. It is refused unless the
    /// session runs Claude Code and shows no dialog, and it never answers a
    /// dialog or runs a command. Check and paste happen under the state lock,
    /// so that a dialog cannot come in between.
    pub(crate) fn remote_say(self: &Arc<Self>, id: &str, text: &str) -> Result<()> {
        let text = message(text)?;
        let state = self.state();
        let session = state.snapshot.session(id).with_context(|| format!("there is no session {id}"))?;
        ensure!(session.running(), "session {id} is not running");
        ensure!(
            session.kind == SessionKind::Claude,
            "session {id} is a shell: only Claude sessions take messages"
        );
        ensure!(
            !dialog_open(&state, id),
            "session {id} is asking for permission: answer it in the app first"
        );
        let process = state.processes.get(id).context("the session has no terminal")?;
        // Claude Code may be asking whether to trust the folder, and Enter would say yes.
        ensure!(
            process.hooked,
            "session {id} has not started yet: answer what Claude Code asks in the app first"
        );
        let terminal = Arc::clone(&process.terminal);
        let paste = terminal.lock().paste(&text);
        // Without the marks of a paste, each line would be sent by itself, and
        // the second one could be a command.
        ensure!(
            paste.starts_with(b"\x1b[200~") || !text.contains('\n'),
            "session {id} can't take a message of several lines now: send it in one"
        );
        terminal.write(paste);
        self.submit(state, id, text.len())
    }

    /// Types a command of Claude Code for the remote control. Only for a
    /// session that does nothing, so that it runs now and not after a turn that
    /// the user did not think of. No hook says that a turn ended for these.
    pub(crate) fn remote_command(
        self: &Arc<Self>,
        id: &str,
        conversation: Option<&str>,
        command: &Command,
    ) -> Result<()> {
        let state = self.state();
        let session = state.snapshot.session(id).with_context(|| format!("there is no session {id}"))?;
        ensure!(session.running(), "session {id} is not running");
        ensure!(session.kind == SessionKind::Claude, "session {id} is a shell: it takes no commands");
        ensure!(
            !dialog_open(&state, id),
            "session {id} is asking for permission: answer it in the app first"
        );
        let process = state.processes.get(id).context("the session has no terminal")?;
        ensure!(
            process.hooked,
            "session {id} has not started yet: answer what Claude Code asks in the app first"
        );
        ensure!(
            matches!(session.live.state, Activity::Idle | Activity::Waiting | Activity::Background),
            "session {id} is working: wait until it ends, or stop it first"
        );
        ensure!(
            session.claude_id.as_deref() == conversation,
            "the conversation of session {id} is another one now: nothing was done"
        );
        let text = match command {
            Command::Clear => {
                ensure!(
                    state.session_flow(id).is_none(),
                    "session {id} has work that is not finished: its conversation is needed for it"
                );
                "/clear".to_owned()
            }
            Command::Compact { instructions } => {
                // One line without control characters: it can't be anything but the rest of the command.
                let words: Vec<_> = instructions.split(remote::unseen).filter(|w| !w.is_empty()).collect();
                format!("/compact {}", live::clip(&words.join(" "), COMPACT_MAX)).trim_end().to_owned()
            }
        };
        let terminal = Arc::clone(&process.terminal);
        let run = process.run;
        let refusals = compact_refusals(&terminal);
        let paste = terminal.lock().paste(&text);
        terminal.write(paste);
        self.submit(state, id, text.len())?;
        if matches!(command, Command::Compact { .. }) {
            let (core, id) = (Arc::clone(self), id.to_owned());
            thread::spawn(move || core.watch_compact(&id, run, &terminal, refusals));
        }
        Ok(())
    }

    /// Claude Code says that it begins to compact, and nothing else if there is
    /// nothing to compact: only its screen says so. Without this the session
    /// would look as if it compacted for ever.
    fn watch_compact(&self, id: &str, run: u64, terminal: &Terminal, before: usize) {
        let end = Instant::now() + COMPACT_WATCH;
        while Instant::now() < end {
            thread::sleep(Duration::from_millis(200));
            if compact_refusals(terminal) <= before {
                continue;
            }
            let mut state = self.state();
            let compacting = state.snapshot.session(id).is_some_and(|s| s.live.state == Activity::Compacting);
            if state.processes.get(id).is_some_and(|p| p.run == run) && compacting {
                self.update(&mut state, id, |s| live::interrupted(&mut s.live, now()));
                return;
            }
        }
    }

    /// The screen of a Claude session, for the remote control. Not of a shell.
    pub(crate) fn remote_screen(&self, id: &str) -> Result<String> {
        let is_claude = find(&self.state(), id)?.kind == SessionKind::Claude;
        ensure!(is_claude, "session {id} is a shell: only the screen of a Claude session can be read");
        let terminal = self.running_terminal(id)?;
        Ok(terminal.lock().text(0))
    }

    /// Stops the turn of a Claude session that works. Claude Code runs no hook
    /// for it, so the session is idle from here.
    pub(crate) fn interrupt(&self, id: &str, since: Millis) -> Result<()> {
        let mut state = self.state();
        let session = state.snapshot.session(id).with_context(|| format!("there is no session {id}"))?;
        ensure!(session.running(), "session {id} is not running");
        ensure!(
            session.kind == SessionKind::Claude,
            "session {id} is a shell: only Claude sessions can be interrupted"
        );
        ensure!(
            !dialog_open(&state, id),
            "session {id} is asking for permission: answer it in the app first"
        );
        ensure!(
            matches!(session.live.state, Activity::Working | Activity::Compacting),
            "session {id} is not working, so there is nothing to interrupt"
        );
        ensure!(session.live.since == since, "that turn of session {id} already ended");
        let terminal = state.processes.get(id).map(|p| Arc::clone(&p.terminal));
        let terminal = terminal.context("the session has no terminal")?;
        // One Escape: two open something else in Claude Code.
        terminal.write(ESCAPE);
        self.update(&mut state, id, |s| live::interrupted(&mut s.live, now()));
        Ok(())
    }

    /// The user looked at the turn that a session ended, and that waits since `since`.
    pub(crate) fn seen(&self, id: &str, since: Millis) -> Result<()> {
        let mut state = self.state();
        let session = state.snapshot.session(id).with_context(|| format!("there is no session {id}"))?;
        ensure!(session.live.since == since, "session {id} waits for something newer");
        if session.live.seen {
            return Ok(());
        }
        ensure!(session.ended_turn(), "session {id} did not just end its turn");
        self.update(&mut state, id, |s| s.live.seen = true);
        Ok(())
    }

    /// Presses Enter after a paste of `length` bytes, and maybe again. Only
    /// the first Enter comes if Claude Code is working: it takes a prompt
    /// that comes meanwhile later, and no hook says so.
    pub(crate) fn submit(
        self: &Arc<Self>,
        state: MutexGuard<'_, State>,
        id: &str,
        length: usize,
    ) -> Result<()> {
        let is_claude = find(&state, id)?.kind == SessionKind::Claude;
        let waiting = matches!(
            state.snapshot.session(id).map(|s| s.live.state),
            Some(Activity::Idle | Activity::Waiting | Activity::Background)
        );
        let process = state.processes.get(id).context("the session has no terminal")?;
        let (run, taken) = (process.run, process.taken);
        let retry = is_claude && waiting;
        drop(state);
        let (core, id) = (Arc::clone(self), id.to_owned());
        thread::spawn(move || {
            // Enter counts as part of the paste if it comes before Claude Code
            // has taken it in, which takes longer for longer ones.
            thread::sleep(Duration::from_millis(150 + (length as u64 / 20).min(850)));
            if !core.press(&id, run, None) || !retry {
                return;
            }
            for _ in 1..SUBMIT_TRIES {
                thread::sleep(SUBMIT_RETRY);
                if !core.press(&id, run, Some(taken)) {
                    return;
                }
            }
        });
        Ok(())
    }

    /// Presses Enter if no dialog is open, since Enter would answer it. With
    /// `prompts`, only while Claude Code has taken none since. The check and
    /// the key are under the state lock, so nothing comes in between. False if
    /// Enter was not pressed.
    fn press(&self, id: &str, run: u64, taken: Option<u64>) -> bool {
        let state = self.state();
        let Some(process) = state.processes.get(id).filter(|p| p.run == run) else { return false };
        if taken.is_some_and(|taken| taken != process.taken) {
            return false;
        }
        if dialog_open(&state, id) {
            // The text stays typed in Claude Code, for the user to see.
            log!("session {id}: Enter not sent while a dialog is open");
            return false;
        }
        process.terminal.write("\r");
        true
    }

    /// Notes what keys do that Claude Code does not report.
    pub(crate) fn typed(&self, id: &str, keys: &[u8]) {
        let Some(denied) = live::answers_dialog(keys) else { return };
        let mut state = self.state();
        if state.snapshot.session(id).is_none_or(|s| s.live.state != Activity::Permission) {
            return;
        }
        let next = state.processes.get_mut(id).and_then(|p| {
            p.permissions.answered_in_terminal();
            p.permissions.current().cloned()
        });
        self.after_dialog(&mut state, id, denied, next);
    }

    pub(crate) fn answer_permission(
        &self,
        id: &str,
        permission: u64,
        answer: PermissionAnswer,
    ) -> Result<()> {
        let mut state = self.state();
        find(&state, id)?;
        let queue = state.processes.get_mut(id).map(|p| &mut p.permissions);
        let Some((queue, current)) = queue.and_then(|q| q.current().cloned().map(|c| (q, c))) else {
            bail!("session {id} is not asking for permission, or it can only be answered in its terminal");
        };
        // A button of an earlier dialog must not answer this one.
        ensure!(
            current.id == permission,
            "permission {permission} is over: session {id} is asking about another one now"
        );
        ensure!(
            answer != PermissionAnswer::AllowAlways || current.can_remember,
            "this permission can only be given once"
        );
        let received = queue.answer(answer);
        let next = queue.current().cloned();
        self.after_dialog(&mut state, id, answer == PermissionAnswer::Deny, next);
        ensure!(received, "the question was already answered");
        Ok(())
    }

    /// Shows the next dialog, or that there are no more.
    fn after_dialog(&self, state: &mut State, id: &str, denied: bool, next: Option<Permission>) {
        self.update(state, id, |s| match &next {
            Some(permission) => live::ask(&mut s.live, permission, now()),
            None => live::answered(&mut s.live, denied, now()),
        });
    }

    /// Returns what the hook must tell Claude Code. For a permission dialog,
    /// that is when it is answered.
    pub(crate) fn hook(
        self: &Arc<Self>,
        id: &str,
        run: Option<u64>,
        event: &str,
        payload: &Value,
    ) -> Result<HookOutput> {
        let session = {
            let state = self.state();
            // Late hooks of a process that ended say nothing about what runs now.
            Some(find(&state, id)?).filter(|session| session.running() && state.is_current(id, run))
        };
        let Some(session) = session else { return Ok(HookOutput::default()) };
        if event == "PreToolUse"
            && let Some(reason) = self.denies(&session, payload)
        {
            return Ok(deny(&reason));
        }
        if let Some(of) = &session.plan
            && let Ok(project) = self.store.project(session.project)
        {
            self.stage_hook(&project, of, id, event, payload);
        }
        let mut state = self.state();
        if !state.is_current(id, run) {
            return Ok(HookOutput::default());
        }
        if let Some(cwd) = payload["cwd"].as_str().filter(|cwd| !cwd.is_empty())
            && let Some(process) = state.processes.get_mut(id)
        {
            process.cwd = Some(PathBuf::from(cwd));
        }
        // Not one that an earlier dialog had, nor an earlier core.
        let permission_id = state.next_permission;
        state.next_permission += 1;
        let mut answer = None;
        let mut dialog = None;
        if let Some(process) = state.processes.get_mut(id) {
            if !std::mem::replace(&mut process.hooked, true) {
                // Nothing else may change, and someone may wait for this.
                self.changed.notify_all();
            }
            // What says that Claude Code took a `/compact` or a `/clear`: they are no prompts.
            process.taken += u64::from(matches!(event, "PreCompact" | "SessionEnd"));
            let queue = &mut process.permissions;
            match event {
                "PermissionRequest" if payload["tool_name"] != "AskUserQuestion" => {
                    answer = Some(queue.push(permission_id, payload, live::details(&payload["tool_input"])));
                }
                "PostToolUse" => queue.tool_ran(payload),
                "UserPromptSubmit" => {
                    process.prompts += 1;
                    process.taken += 1;
                    process.prompt = payload["prompt"].as_str().map(str::to_owned);
                    queue.clear();
                }
                "SessionStart" | "SessionEnd" | "Stop" => {
                    queue.clear();
                    // If it did not arrive by now, it is typed again.
                    process.typed = None;
                }
                _ => {}
            }
            dialog = process.permissions.current().cloned();
            if event == "SessionStart" {
                // It has nothing of the earlier conversation, or only a summary.
                process.remembered.clear();
            }
        }
        let mailed = event == "UserPromptSubmit"
            && self.mail_arrived(&mut state, id, payload["prompt"].as_str().unwrap_or_default());
        // Before the flow goes on: what it says now is about this moment.
        let work = match event {
            // One that is resumed knows it already.
            "SessionStart" if payload["source"] != "resume" => starting_work(&state, id),
            "UserPromptSubmit" if !mailed => state.flows.get(id).and_then(|flow| flow.arriving_task(payload)),
            _ => None,
        };
        // Only a task waits for its background work. Any other session is the
        // user's, who has to know that it answered, also with a server running.
        let background = match event {
            "Stop" if state.waits_on_background(id) => {
                let mut waits = live::background_tasks(payload);
                waits.extend(state.awaited(id));
                waits
            }
            _ => vec![],
        };
        self.update(&mut state, id, |s| {
            // It changes with /clear and /resume.
            if event == "SessionStart"
                && let Some(claude_id) = payload["session_id"].as_str()
            {
                s.claude_id = Some(claude_id.to_owned());
            }
            match &dialog {
                // Whatever else happens meanwhile, the user is needed.
                Some(permission) => live::ask(&mut s.live, permission, now()),
                None if !background.is_empty() => live::wait_background(&mut s.live, &background, now()),
                None => live::hook(&mut s.live, event, payload, now()),
            }
        });
        // After the change to waiting that the update published, so that a
        // listener finds the session waiting when it gets the turn.
        // A turn that waits for its background work is not over: nothing is
        // published for it, and its prompt stays for the turn that ends.
        if event == "Stop" && background.is_empty() {
            let prompt = state.processes.get_mut(id).and_then(|p| p.prompt.take());
            let text = payload["last_assistant_message"].as_str().unwrap_or_default().to_owned();
            publish_turn(&mut state, EndedTurn { session: id.to_owned(), prompt, text });
        }
        if mailed {
            self.flow_mailed(&mut state, id);
        } else {
            self.flow_hook(&mut state, id, event, payload);
        }
        let mail = match event {
            "PostToolUse" => self.mail_for(&mut state, Reader::Session(id, None)),
            _ => None,
        };
        self.deliver(&mut state, id);
        let checks = if event == "UserPromptSubmit" { self.checks_hint(&state, id) } else { None };
        drop(state);
        if event == "SessionEnd" && payload["reason"] == "clear" {
            // The conversation ends, and the session goes on with another.
            self.remember_session(id, payload["transcript_path"].as_str().map(PathBuf::from));
        }
        if let Some(work) = work {
            let block = self.session_memory(id, &work);
            return Ok(if block.is_empty() { HookOutput::default() } else { tell(event, &block) });
        }
        if let Some(checks) = checks {
            return Ok(tell(event, &checks));
        }
        if let Some(mail) = mail {
            return Ok(tell(event, &mail));
        }
        Ok(answer.and_then(|a| a.recv().ok()).unwrap_or_default())
    }

    /// Why Claude must do something in another way, if so.
    fn denies(&self, session: &Session, payload: &Value) -> Option<String> {
        let tool = payload["tool_name"].as_str()?;
        if tool == "AskUserQuestion" {
            // Its questions are only seen in the terminal.
            return self.prompts().render("hooks.deny_ask", &[]).ok();
        }
        if matches!(tool, "Agent" | "Task" | "Workflow") {
            // `bcode delegate` does it, where the user sees it. Task is its old name.
            return self.prompts().render("hooks.deny_agent", &[]).ok();
        }
        let project = self.store.project(session.project).ok()?;
        if let Some(reason) = self.forbids(&project, session.plan.as_ref(), payload) {
            return Some(reason);
        }
        let max = project.config.read_guard?;
        let cwd = Path::new(payload["cwd"].as_str().unwrap_or_default());
        let folders = session.plan.as_ref().and_then(|of| self.state().folders(of, &project).ok());
        let mut roots: Vec<_> = match folders {
            Some(folders) => folders.own.into_iter().chain(folders.others).map(|(_, path)| path).collect(),
            None => project.folders.into_iter().map(|folder| folder.path).collect(),
        };
        // Claude names them by their real path, although we know them by a link.
        let real: Vec<_> = roots.iter().filter_map(|root| root.canonicalize().ok()).collect();
        roots.extend(real);
        let roots: Vec<_> = roots.iter().map(PathBuf::as_path).collect();
        let files = read_guard::files(tool, &payload["tool_input"], cwd, &roots, max);
        let is_long = |file: &PathBuf| {
            let is_file = file.metadata().is_ok_and(|file| file.is_file());
            is_file && File::open(file).is_ok_and(|text| read_guard::is_long(BufReader::new(text), max))
        };
        let file = files.into_iter().find(is_long)?;
        let name = file.strip_prefix(cwd).unwrap_or(&file).to_string_lossy().into_owned();
        let variables = [("file", name.as_str()), ("min_lines", &max.to_string())];
        self.prompts().render("hooks.read_guard", &variables).ok()
    }

    pub(crate) fn status_line(&self, id: &str, run: Option<u64>, payload: &Value) {
        let mut state = self.state();
        if state.is_current(id, run) {
            self.update(&mut state, id, |s| live::status_line(&mut s.live, payload));
            let run = state.processes.get(id).map(|p| p.run).or(run);
            self.status_cost(&mut state, id, run, payload);
        }
    }
}

/// What Claude knows from this event on.
pub(crate) fn tell(event: &str, context: &str) -> HookOutput {
    let output = json!({"hookEventName": event, "additionalContext": context});
    HookOutput { stdout: Some(json!({ "hookSpecificOutput": output })) }
}

pub(crate) fn deny(reason: &str) -> HookOutput {
    HookOutput {
        stdout: Some(json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }})),
    }
}

/// Whether a permission dialog is on the screen, which Enter would answer.
pub(crate) fn dialog_open(state: &State, id: &str) -> bool {
    state.snapshot.session(id).is_some_and(|s| s.live.state == Activity::Permission)
        || state.processes.get(id).is_some_and(|p| p.permissions.current().is_some())
}

/// What the remote control types. Control characters are dropped, so that no
/// escape sequence reaches the terminal, and nothing that Claude Code would
/// take as a command is let through.
fn message(text: &str) -> Result<String> {
    let clean: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
    match remote::read(&clean) {
        Line::Empty => bail!("the message is empty"),
        Line::Shell | Line::Slash { .. } => {
            bail!("a message that starts with ! or / would run a command: write it in the app")
        }
        Line::Text => Ok(clean.trim().to_owned()),
    }
}

/// How many times the screen says that there was nothing to compact.
fn compact_refusals(terminal: &Terminal) -> usize {
    terminal.lock().text(0).matches("Not enough messages to compact").count()
}

fn find(state: &State, id: &str) -> Result<Session> {
    state.snapshot.session(id).cloned().with_context(|| format!("there is no session {id}"))
}

/// Called from the terminal's threads.
fn on_terminal_event(core: &Weak<Core>, id: &str, run: u64, event: TermEvent) {
    let Some(core) = core.upgrade() else { return };
    match event {
        TermEvent::Title(title) => {
            let title = title.as_deref().and_then(live::clean_title);
            let mut state = core.state();
            if state.processes.get(id).is_some_and(|p| p.run == run) {
                core.update(&mut state, id, |s| s.title = title);
            }
        }
        TermEvent::Exit(code) => core.on_exit(id, run, code),
        // Clients see these in the output.
        TermEvent::Wake | TermEvent::Bell | TermEvent::Copy(_) => {}
    }
}

/// Ends the process and what it runs, if it did not end when asked.
fn force_kill(terminal: &Terminal) {
    #[cfg(unix)]
    if terminal.exit().is_none()
        && let Some(pid) = terminal.pid()
    {
        // SAFETY: a plain system call. The process leads its own group, and
        // its id is not reused before it is waited for, which sets `exit`.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    terminal.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_short_and_free() {
        let mut tried = Vec::new();
        let id = new_id(|id| {
            tried.push(id.to_owned());
            tried.len() < 3
        });
        assert_eq!(id.len(), 4);
        assert_eq!((tried.len(), tried.last()), (3, Some(&id)));
    }

    #[test]
    fn messages_keep_only_text() {
        assert_eq!(message("  hola\r\n\tchau\x1b[201~ ").unwrap(), "hola\n\tchau[201~");
        assert_eq!(message("\x07 hola").unwrap(), "hola");
        for text in ["", " \n\t", "\x1b"] {
            assert!(message(text).unwrap_err().to_string().contains("empty"), "{text:?}");
        }
        for text in ["/clear", " !ls", "\n/compact", "\u{200B}/clear", "\u{FEFF} \u{2060}!ls"] {
            assert!(message(text).unwrap_err().to_string().contains("would run"), "{text:?}");
        }
        assert_eq!(message("ls /tmp; /x").unwrap(), "ls /tmp; /x");
    }
}

/// With a fake Claude Code, which is a shell script.
#[cfg(all(test, unix))]
mod remote_tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc::RecvTimeoutError;

    use crate::Config;
    use bc_proto::{NewFolder, Snapshot};

    /// A core with a project, and a fake Claude Code that writes what it gets
    /// to `input`, unchanged: its terminal is raw, so Enter arrives as "\r".
    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        core: Arc<Core>,
        project: bc_proto::Project,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let (home, api) = (dir.path().join("home"), dir.path().join("api"));
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&api).unwrap();
            let claude = dir.path().join("claude");
            let script = format!(
                "#!/bin/sh\nstty raw -echo\nprintf '\\033[?2004hready'\nexec tee '{}'\n",
                home.join("input").display()
            );
            std::fs::write(&claude, script).unwrap();
            std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let config = Config {
                home: home.clone(),
                claude: vec![claude.display().to_string()],
                claude_dir: dir.path().join("claude-dir"),
                shell: "/bin/sh".into(),
                bc: dir.path().join("bcode"),
                env: Some(vec![("PATH".into(), std::env::var("PATH").unwrap_or_default())]),
                // Nothing waits for the user in these tests, unless they say so.
                silent_start: Duration::from_secs(3600),
                idle_timeout: None,
                settle: Duration::ZERO,
                clear_timeout: Duration::from_secs(1),
                caffeinate: None,
                telegram_api: String::new(),
            };
            let core = Core::open(config).unwrap();
            let folder = NewFolder { path: api, alias: None };
            let project = core.create_project("tienda", vec![folder]).unwrap();
            Self { _dir: dir, home, core, project }
        }

        fn start(&self, kind: SessionKind, args: &[&str]) -> Session {
            let start = StartSession {
                place: Place::Folder(self.project.folders[0].id),
                kind,
                name: None,
                args: args.iter().map(|s| s.to_string()).collect(),
                size: Size::default(),
                beside: None,
            };
            let session = self.core.start_session(start).unwrap();
            if kind == SessionKind::Claude {
                // Raw mode comes first in the script: wait for it, or the input waits for a newline.
                wait_for(|| self.core.terminal(&session.id).unwrap().lock().text(0).contains("ready"));
            }
            session
        }

        /// Starts Claude Code and its first hook, so that it is ready for text.
        fn claude(&self) -> Session {
            let session = self.start(SessionKind::Claude, &[]);
            self.core.hook(&session.id, None, "SessionStart", &json!({"session_id": "c"})).unwrap();
            session
        }

        fn input(&self) -> String {
            std::fs::read_to_string(self.home.join("input")).unwrap_or_default()
        }

        fn snapshot(&self) -> Snapshot {
            self.core.state().snapshot.clone()
        }

        fn live(&self, id: &str) -> Live {
            self.snapshot().session(id).unwrap().live.clone()
        }

        fn hook(&self, id: &str, event: &str, payload: Value) {
            self.core.hook(id, None, event, &payload).unwrap();
        }

        /// What Claude Code shows when it asks for permission, without waiting for an answer.
        fn dialog(&self, id: &str) {
            let payload = json!({"notification_type": "permission_prompt", "message": "needs permission"});
            self.hook(id, "Notification", payload);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.core.close();
        }
    }

    fn wait_for(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < end, "timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn enters(input: &str) -> usize {
        input.matches('\r').count()
    }

    #[test]
    fn only_running_claude_sessions_that_were_started_take_messages() {
        let f = Fixture::new();
        let shell = f.start(SessionKind::Shell, &["cat"]);
        let error = f.core.remote_say(&shell.id, "hola").unwrap_err().to_string();
        assert!(error.contains("is a shell"), "{error}");

        let claude = f.start(SessionKind::Claude, &[]);
        let error = f.core.remote_say(&claude.id, "hola").unwrap_err().to_string();
        assert!(error.contains("has not started yet"), "{error}");
        assert_eq!(f.input(), "");

        f.hook(&claude.id, "SessionStart", json!({"session_id": "c"}));
        f.dialog(&claude.id);
        let error = f.core.remote_say(&claude.id, "hola").unwrap_err().to_string();
        assert!(error.contains("asking for permission"), "{error}");
        f.hook(&claude.id, "UserPromptSubmit", json!({}));

        let ended = f.start(SessionKind::Shell, &["true"]);
        wait_for(|| !f.snapshot().session(&ended.id).unwrap().running());
        let error = f.core.remote_say(&ended.id, "hola").unwrap_err().to_string();
        assert!(error.contains("is not running"), "{error}");
        assert_eq!(f.input(), "");
    }

    #[test]
    fn a_message_is_pasted_and_submitted_once_when_claude_waits() {
        let f = Fixture::new();
        let s = f.claude();
        f.core.remote_say(&s.id, "hola\x1b[31m\r\nchau").unwrap();
        wait_for(|| f.input().ends_with('\r'));
        // Escape sequences are not sent, only the markers of the paste.
        assert_eq!(f.input(), "\x1b[200~hola[31m\rchau\x1b[201~\r");
        // Claude Code took no prompt, so the Enter is tried again.
        wait_for(|| enters(&f.input()) == 2);
    }

    #[test]
    fn no_enter_when_a_dialog_comes_between_the_paste_and_the_enter() {
        let f = Fixture::new();
        let s = f.claude();
        f.core.remote_say(&s.id, "hola").unwrap();
        f.dialog(&s.id);
        thread::sleep(Duration::from_millis(600));
        assert_eq!(f.input(), "\x1b[200~hola\x1b[201~");
        // The dialog is still there, and nothing else was sent.
        assert_eq!(f.live(&s.id).state, Activity::Permission);
    }

    #[test]
    fn no_retry_of_enter_when_a_dialog_comes_after_the_first_one() {
        let f = Fixture::new();
        let s = f.claude();
        f.core.remote_say(&s.id, "hola").unwrap();
        wait_for(|| enters(&f.input()) == 1);
        f.dialog(&s.id);
        // The retry would come after this, if the dialog did not stop it.
        thread::sleep(SUBMIT_RETRY + Duration::from_millis(400));
        assert_eq!(enters(&f.input()), 1);
    }

    #[test]
    fn a_message_to_a_working_claude_is_submitted_once() {
        let f = Fixture::new();
        let s = f.claude();
        f.hook(&s.id, "PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "sleep 9"}}));
        assert_eq!(f.live(&s.id).state, Activity::Working);
        f.core.remote_say(&s.id, "hola").unwrap();
        wait_for(|| enters(&f.input()) == 1);
        thread::sleep(SUBMIT_RETRY * 2);
        assert_eq!(enters(&f.input()), 1);
    }

    #[test]
    fn interrupt_writes_one_escape_and_leaves_claude_idle() {
        let f = Fixture::new();
        let s = f.claude();
        let shell = f.start(SessionKind::Shell, &["cat"]);
        let error = f.core.interrupt(&s.id, f.live(&s.id).since).unwrap_err().to_string();
        assert!(error.contains("nothing to interrupt"), "{error}");
        let error = f.core.interrupt(&shell.id, 0).unwrap_err().to_string();
        assert!(error.contains("is a shell"), "{error}");

        f.hook(&s.id, "PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "sleep 9"}}));
        f.dialog(&s.id);
        let error = f.core.interrupt(&s.id, f.live(&s.id).since).unwrap_err().to_string();
        assert!(error.contains("asking for permission"), "{error}");
        assert_eq!(f.input(), "");

        f.hook(&s.id, "PostToolUse", json!({"tool_name": "Bash", "tool_input": {}}));
        f.hook(&s.id, "PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "sleep 9"}}));
        f.core.interrupt(&s.id, f.live(&s.id).since).unwrap();
        wait_for(|| f.input() == "\x1b");
        thread::sleep(Duration::from_millis(200));
        assert_eq!(f.input(), "\x1b");
        assert_eq!(f.live(&s.id).state, Activity::Idle);
        assert!(f.core.interrupt(&s.id, f.live(&s.id).since).is_err());
    }

    #[test]
    fn a_turn_that_is_another_one_is_not_interrupted() {
        let f = Fixture::new();
        let s = f.claude();
        f.hook(&s.id, "UserPromptSubmit", json!({"prompt": "a"}));
        let error = f.core.interrupt(&s.id, f.live(&s.id).since - 1).unwrap_err().to_string();
        assert!(error.contains("already ended"), "{error}");
        assert_eq!(f.input(), "");
    }

    #[test]
    fn a_command_is_typed_only_in_a_session_that_does_nothing_and_in_its_conversation() {
        let f = Fixture::new();
        let shell = f.start(SessionKind::Shell, &["cat"]);
        let s = f.claude();
        let clear = |id: &str, conversation| {
            f.core.remote_command(id, conversation, &Command::Clear).unwrap_err().to_string()
        };
        assert!(clear(&shell.id, None).contains("is a shell"));
        assert!(clear(&s.id, Some("other")).contains("another one"));
        f.hook(&s.id, "UserPromptSubmit", json!({"prompt": "a"}));
        assert!(clear(&s.id, Some("c")).contains("is working"));
        f.dialog(&s.id);
        assert!(clear(&s.id, Some("c")).contains("asking for permission"));
        assert_eq!(f.input(), "");
    }

    #[test]
    fn a_command_is_one_line_and_enter_stops_once_claude_took_it() {
        let f = Fixture::new();
        let s = f.claude();
        let command = Command::Compact { instructions: "the plan\r\n/exit\x1b[31m".into() };
        f.core.remote_command(&s.id, Some("c"), &command).unwrap();
        wait_for(|| enters(&f.input()) == 1);
        assert_eq!(f.input(), "\x1b[200~/compact the plan /exit [31m\x1b[201~\r");
        f.hook(&s.id, "PreCompact", json!({"trigger": "manual"}));
        thread::sleep(SUBMIT_RETRY + Duration::from_millis(400));
        assert_eq!(enters(&f.input()), 1);
        assert_eq!(f.live(&s.id).state, Activity::Compacting);
    }

    #[test]
    fn no_enter_for_a_command_when_a_dialog_comes_after_the_paste() {
        let f = Fixture::new();
        let s = f.claude();
        f.core.remote_command(&s.id, Some("c"), &Command::Clear).unwrap();
        f.dialog(&s.id);
        thread::sleep(Duration::from_millis(600));
        assert_eq!(f.input(), "\x1b[200~/clear\x1b[201~");
    }

    #[test]
    fn only_the_screen_of_claude_can_be_read() {
        let f = Fixture::new();
        let shell = f.start(SessionKind::Shell, &["cat"]);
        assert!(f.core.remote_screen(&shell.id).unwrap_err().to_string().contains("is a shell"));
        assert!(f.core.remote_screen(&f.claude().id).unwrap().contains("ready"));
    }

    #[test]
    fn whole_turns_come_after_the_change_to_waiting() {
        let f = Fixture::new();
        let s = f.claude();
        let turns = f.core.turns();
        let (_, events) = f.core.listen();
        f.hook(&s.id, "UserPromptSubmit", json!({"prompt": "resume el repo"}));
        let answer = "x".repeat(1000);
        f.hook(&s.id, "Stop", json!({"last_assistant_message": answer}));

        let turn = turns.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(turn.session, s.id);
        assert_eq!(turn.prompt.as_deref(), Some("resume el repo"));
        assert_eq!(turn.text, answer);
        // The change was published before the turn was sent.
        let waiting = events
            .try_iter()
            .flatten()
            .any(|e| matches!(&e.change, Change::Session(s) if s.live.state == Activity::Waiting));
        assert!(waiting);
        assert!(f.live(&s.id).message.unwrap().chars().count() <= 300);

        // The prompt belongs to one turn only.
        f.hook(&s.id, "Stop", json!({"last_assistant_message": "otra"}));
        assert_eq!(turns.recv_timeout(Duration::from_secs(5)).unwrap().prompt, None);
    }

    #[test]
    fn without_a_task_a_turn_with_background_work_ends_as_any_other() {
        let f = Fixture::new();
        let s = f.claude();
        let turns = f.core.turns();
        f.hook(&s.id, "UserPromptSubmit", json!({"prompt": "start the server"}));
        let server = json!([{"id": "t1", "status": "running", "description": "dev server"}]);
        f.hook(&s.id, "Stop", json!({"last_assistant_message": "it runs", "background_tasks": server}));
        let turn = turns.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((turn.prompt.as_deref(), turn.text.as_str()), (Some("start the server"), "it runs"));
        assert_eq!(f.live(&s.id).state, Activity::Waiting, "the user is told that it answered");
    }

    #[test]
    fn a_turn_listener_that_falls_behind_is_dropped() {
        let f = Fixture::new();
        let s = f.claude();
        let turns = f.core.turns();
        for _ in 0..200 {
            f.hook(&s.id, "Stop", json!({"last_assistant_message": "hola"}));
        }
        let mut received = 0;
        loop {
            match turns.recv_timeout(Duration::from_secs(5)) {
                Ok(_) => received += 1,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(e) => panic!("{e}"),
            }
        }
        assert!(received < 200, "{received}");
    }
}
