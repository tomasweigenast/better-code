use std::collections::BTreeSet;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::read_guard;
use bc_proto::{
    Activity, Agent, Change, FolderId, HookOutput, Live, Permission, PermissionAnswer, Place, PlanRef,
    Project, Question, Session, SessionKind, SessionStatus, Size, StartSession, Usage, now,
};
use bc_term::{Event as TermEvent, GridSize, Spawn, Terminal};
use serde_json::{Value, json};

use crate::agents::Work;
use crate::core::{Process, State};
use crate::memory::starting_work;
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
        let (project, folder, cwd) = match start.place {
            Place::Folder(id) => {
                let project = self.store.folder_project(id)?;
                let folder = project.folders.iter().find(|f| f.id == id).context("the folder was removed")?;
                let cwd = Self::canonical(&folder.path)?;
                (project, id, cwd)
            }
            Place::Directory(dir) => {
                let (project, folder) = self.resolve(&dir, None)?;
                (project, folder, Self::canonical(&dir)?)
            }
        };
        let StartSession { kind, name, args, size, .. } = start;
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        self.open_session(NewSession { project, folder, cwd, kind, name, plan: None, args, size })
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
            hooked: false,
            permissions: Queue::default(),
            remembered: BTreeSet::new(),
            told_to_end: false,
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
        let state = self.state();
        let is_claude = find(&state, id)?.kind == SessionKind::Claude;
        let before = state.processes.get(id).map(|p| (p.run, p.prompts));
        drop(state);
        let (core, id, length) = (Arc::clone(self), id.to_owned(), text.len());
        thread::spawn(move || {
            // Enter counts as part of the paste if it comes before Claude Code
            // has taken it in, which takes longer for longer ones.
            thread::sleep(Duration::from_millis(150 + (length as u64 / 20).min(850)));
            terminal.write("\r");
            for _ in 1..SUBMIT_TRIES {
                thread::sleep(SUBMIT_RETRY);
                // An extra Enter on an empty prompt does nothing.
                let now = core.state().processes.get(&id).map(|p| (p.run, p.prompts));
                if !is_claude || now != before {
                    return;
                }
                terminal.write("\r");
            }
        });
        Ok(())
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

    pub(crate) fn answer_permission(&self, id: &str, answer: PermissionAnswer) -> Result<()> {
        let mut state = self.state();
        find(&state, id)?;
        let queue = state.processes.get_mut(id).map(|p| &mut p.permissions);
        let Some((queue, current)) = queue.and_then(|q| q.current().cloned().map(|c| (q, c))) else {
            bail!("session {id} is not asking for permission, or it can only be answered in its terminal");
        };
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
        let mut answer = None;
        let mut dialog = None;
        if let Some(process) = state.processes.get_mut(id) {
            if !std::mem::replace(&mut process.hooked, true) {
                // Nothing else may change, and someone may wait for this.
                self.changed.notify_all();
            }
            let queue = &mut process.permissions;
            match event {
                "PermissionRequest" if payload["tool_name"] != "AskUserQuestion" => {
                    answer = Some(queue.push(payload, live::summary(&payload["tool_input"])));
                }
                "PostToolUse" => queue.tool_ran(payload),
                "UserPromptSubmit" => {
                    process.prompts += 1;
                    queue.clear();
                }
                "SessionStart" | "SessionEnd" | "Stop" => queue.clear(),
                _ => {}
            }
            dialog = process.permissions.current().cloned();
            if event == "SessionStart" {
                // It has nothing of the earlier conversation, or only a summary.
                process.remembered.clear();
            }
        }
        // Before the flow goes on: what it says now is about this moment.
        let work = match event {
            // One that is resumed knows it already.
            "SessionStart" if payload["source"] != "resume" => starting_work(&state, id),
            "UserPromptSubmit" => state.flows.get(id).and_then(|flow| flow.arriving_task(payload)),
            _ => None,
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
                None => live::hook(&mut s.live, event, payload, now()),
            }
        });
        self.flow_hook(&mut state, id, event, payload);
        drop(state);
        if event == "SessionEnd" && payload["reason"] == "clear" {
            // The conversation ends, and the session goes on with another.
            self.remember_session(id, payload["transcript_path"].as_str().map(PathBuf::from));
        }
        if let Some(work) = work {
            let block = self.session_memory(id, &work);
            return Ok(if block.is_empty() { HookOutput::default() } else { tell(event, &block) });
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
fn tell(event: &str, context: &str) -> HookOutput {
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
    use super::new_id;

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
}
