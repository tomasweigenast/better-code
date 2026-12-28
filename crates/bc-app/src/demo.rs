//! `BC_DEMO=1`: made up sessions, to look at the UI without a core.

use std::time::Duration;

use anyhow::{Result, bail};
use async_channel::Sender;
use bc_client::Update;
use bc_proto::{
    Agent, AgentStatus, AgentUpdate, Change, ChecksDecision, Cleaned, Event, Flow, FlowStart, Kept,
    MemoryAction, Plan, PlanStage, PlanStatus, Project, ProjectId, Reply, Request, Session, SessionStatus,
    Settings, Snapshot, Stage, StageStatus, StepState, Task, now,
};
use bc_term::GridSize;
use parking_lot::Mutex;
use serde_json::json;

use crate::core::Link;
use crate::fakes::{ConfigStore, Ledger, MemoryStore, TelegramBot, demo_telegram};
use crate::screen::{Screen, ScreenEvent};

pub struct Demo {
    snapshot: Mutex<Snapshot>,
    updates: Mutex<Option<Sender<Update>>>,
    memory: Mutex<MemoryStore>,
    ledger: Ledger,
    config: Mutex<ConfigStore>,
    telegram: Mutex<TelegramBot>,
}

impl Demo {
    pub fn new() -> Self {
        let mut snapshot: Snapshot = serde_json::from_value(snapshot()).expect("the demo is valid");
        let memory = MemoryStore::sample(1, now());
        snapshot.memory = vec![memory.summary()];
        // Memory is on in the demo, so that its screens have something to show.
        snapshot.settings.memory.enabled = true;
        // BC_DEMO_TELEGRAM picks the state of the remote control, to see each one.
        let telegram = demo_telegram(&std::env::var("BC_DEMO_TELEGRAM").unwrap_or_default());
        snapshot.telegram = telegram.clone();
        Self {
            snapshot: Mutex::new(snapshot),
            updates: Mutex::new(None),
            memory: Mutex::new(memory),
            ledger: Ledger::sample(now()),
            config: Mutex::new(ConfigStore::sample()),
            telegram: Mutex::new(TelegramBot::with(telegram)),
        }
    }

    /// Asks the memory of the demo, and tells the snapshot what changed.
    fn memory(&self, action: &MemoryAction) -> Result<Reply> {
        let mut memory = self.memory.lock();
        let before = memory.summary();
        let reply = memory.handle(action.clone(), now())?;
        let after = memory.summary();
        if after != before {
            self.snapshot.lock().memory = vec![after.clone()];
            self.emit(Change::Memory(after));
        }
        Ok(reply)
    }

    fn change(&self, id: &str, change: impl FnOnce(&mut Session)) -> Result<Reply> {
        let mut snapshot = self.snapshot.lock();
        let Some(session) = snapshot.sessions.iter_mut().find(|s| s.id == id) else {
            bail!("There is no session {id}")
        };
        change(session);
        let session = session.clone();
        self.emit(Change::Session(Box::new(session.clone())));
        Ok(Reply::Session(Box::new(session)))
    }

    fn change_agent(&self, id: &str, change: impl FnOnce(&mut Agent)) -> Result<Reply> {
        let mut snapshot = self.snapshot.lock();
        let Some(agent) = snapshot.agents.iter_mut().find(|a| a.id == id) else {
            bail!("There is no agent {id}")
        };
        change(agent);
        self.emit(Change::Agent(Box::new(agent.clone())));
        Ok(Reply::Ok)
    }

    fn change_flow(&self, id: &str, change: impl FnOnce(&mut Flow)) -> Result<Reply> {
        let mut snapshot = self.snapshot.lock();
        let Some(flow) = snapshot.flows.iter_mut().find(|f| f.id == id) else {
            bail!("The session has no flow")
        };
        change(flow);
        (flow.revision, flow.since) = (flow.revision + 1, now());
        let flow = Box::new(flow.clone());
        self.emit(Change::Flow(flow.clone()));
        Ok(Reply::Flow(flow))
    }

    fn change_plan(&self, id: &str, change: impl FnOnce(&mut Plan)) -> Result<Reply> {
        let mut snapshot = self.snapshot.lock();
        let Some(plan) = snapshot.plans.iter_mut().find(|p| p.id == id) else {
            bail!("There is no plan {id}")
        };
        change(plan);
        let plan = Box::new(plan.clone());
        self.emit(Change::Plan(plan.clone()));
        Ok(Reply::Plan(plan))
    }

    /// Changes the queue of a project.
    fn queue<R>(&self, project: ProjectId, change: impl FnOnce(&mut Vec<Task>) -> R) -> R {
        let mut snapshot = self.snapshot.lock();
        let (mut tasks, others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut snapshot.tasks).into_iter().partition(|t| t.project == project);
        let result = change(&mut tasks);
        self.emit(Change::Queue { project, tasks: tasks.clone() });
        snapshot.tasks = others.into_iter().chain(tasks).collect();
        result
    }

    fn project_of(&self, task: i64) -> Result<ProjectId> {
        let snapshot = self.snapshot.lock();
        let Some(task) = snapshot.tasks.iter().find(|t| t.id == task) else { bail!("There is no such task") };
        Ok(task.project)
    }

    fn start_flow(&self, id: &str, start: &FlowStart) -> Result<Reply> {
        let Some(project) = self.snapshot.lock().session(id).map(|s| s.project) else {
            bail!("There is no session {id}")
        };
        let task = match start {
            FlowStart::Checks => None,
            FlowStart::Text(text) => Some(text.clone()),
            FlowStart::Next | FlowStart::Task(_) => self.queue(project, |tasks| {
                let ix = tasks.iter().position(|t| match start {
                    FlowStart::Task(task) => t.id == *task,
                    _ => t.session.as_ref().is_none_or(|s| s == id),
                })?;
                Some(tasks.remove(ix).text)
            }),
        };
        let stage = if task.is_some() { "working" } else { "checking" };
        let flow = json!({
            "id": id, "session": id, "project": project, "task": task, "stage": stage, "revision": 1, "since": now(),
            "summary": null, "round": 0, "max_rounds": 2, "checks": [], "reason": null, "repos": [],
        });
        self.snapshot.lock().flows.push(serde_json::from_value(flow)?);
        self.change_flow(id, |_| {})
    }

    fn emit(&self, change: Change) {
        if let Some(updates) = &*self.updates.lock() {
            let _ = updates.try_send(Update::Event(Event { seq: 0, change }));
        }
    }
}

impl Link for Demo {
    fn running(&self) -> anyhow::Result<bc_client::Running> {
        // BC_DEMO_CORE=old|other: the core of an older version, of the same or of another protocol.
        let Some(core) = std::env::var_os("BC_DEMO_CORE") else { anyhow::bail!("the demo has no core") };
        let other = core == "other";
        Ok(bc_client::Running {
            version: "0.9.0".into(),
            protocol: if other { bc_proto::PROTOCOL - 1 } else { bc_proto::PROTOCOL },
            state: Some(json!({
                "sessions": [
                    { "id": 1, "kind": "claude", "status": "running", "name": "api" },
                    { "id": 2, "kind": "shell", "status": "running", "name": "logs" }
                ],
                "agents": [ { "status": "running" } ]
            })),
        })
    }

    fn watch(&self, updates: Sender<Update>) {
        match std::env::var("BC_DEMO_CORE").as_deref() {
            Ok("other") => {
                let _ = updates.try_send(Update::OtherVersion);
            }
            Ok(_) => {
                let _ = updates.try_send(Update::Running { version: "0.9.0".into() });
                let _ = updates.try_send(Update::Snapshot(self.snapshot.lock().clone()));
            }
            Err(_) => {
                let _ = updates.try_send(Update::Snapshot(self.snapshot.lock().clone()));
            }
        }
        *self.updates.lock() = Some(updates);
    }

    fn call(&self, request: &Request) -> Result<Reply> {
        std::thread::sleep(Duration::from_millis(50));
        match request {
            Request::GetUi { .. } => Ok(Reply::Value(None)),
            Request::Memory { action, .. } => self.memory(action),
            Request::Usage { filter, by } => Ok(Reply::Usage(self.ledger.report(filter, *by, now()))),
            Request::ChangeSettings { changes, .. } => {
                let mut settings = serde_json::to_value(&self.snapshot.lock().settings)?;
                merge(&mut settings, changes);
                let settings: Settings = serde_json::from_value(settings)?;
                self.snapshot.lock().settings = settings.clone();
                self.emit(Change::Settings(settings.clone()));
                Ok(Reply::Settings(settings))
            }
            Request::SetUi { .. } | Request::Shutdown { .. } => Ok(Reply::Ok),
            Request::AnswerPermission { session, .. } => self.change(session, |s| {
                s.live =
                    serde_json::from_value(json!({ "state": "working", "since": now() })).expect("valid");
            }),
            Request::Seen { session, .. } => self.change(session, |s| s.live.seen = true),
            Request::Kill { session } => self.change(session, |s| {
                s.status = SessionStatus::Ended { code: 0 };
                s.ended_at = Some(now());
            }),
            Request::Resume { session, .. } => self.change(session, |s| {
                s.status = SessionStatus::Running;
                s.started_at = now();
            }),
            Request::RenameSession { session, name } => self.change(session, |s| s.name = name.clone()),
            Request::StartSession(start) => {
                let bc_proto::Place::Folder(folder) = start.place else { bail!("Not in the demo") };
                let mut session = self.snapshot.lock().sessions[0].clone();
                session.id = format!("new-{}", now());
                session.kind = start.kind;
                session.title = None;
                session.folder = folder;
                session.project = folder / 10;
                session.started_at = now();
                session.live = Default::default();
                self.snapshot.lock().sessions.push(session.clone());
                self.change(&session.id, |_| {})
            }
            Request::Answer { question, .. } | Request::DismissQuestion { question } => {
                self.snapshot.lock().questions.retain(|q| q.id != *question);
                self.emit(Change::QuestionClosed(*question));
                Ok(Reply::Ok)
            }
            Request::StopAgent { agent } => self.change_agent(agent, |a| a.status = AgentStatus::Stopped),
            Request::SwitchAgent { agent, choice } => self.change_agent(agent, |a| {
                a.status = AgentStatus::Running;
                a.backend = choice.backend.clone().unwrap_or("claude".into());
                a.model = choice.model.clone();
            }),
            Request::Telegram { action, .. } => {
                let mut bot = self.telegram.lock();
                let reply = bot.handle(action)?;
                let status = bot.status();
                drop(bot);
                self.snapshot.lock().telegram = status.clone();
                self.emit(Change::Telegram(status));
                Ok(reply)
            }
            Request::Backends
            | Request::Prompts
            | Request::Presets
            | Request::SetPrompt { .. }
            | Request::SetBackend { .. } => self.config.lock().handle(request).unwrap_or(Ok(Reply::Ok)),
            Request::RemoveSession { session } => {
                self.snapshot.lock().sessions.retain(|s| s.id != *session);
                self.emit(Change::SessionRemoved(session.clone()));
                Ok(Reply::Ok)
            }
            Request::AddTask { project, text, session } => Ok(Reply::Task(self.queue(*project, |tasks| {
                let (text, session) = (text.clone(), session.clone());
                let task = Task { id: now(), project: *project, session, text, created_at: now() };
                tasks.push(task.clone());
                task
            }))),
            Request::UpdateTask { task, text, session } => self.queue(self.project_of(*task)?, |tasks| {
                let Some(old) = tasks.iter_mut().find(|t| t.id == *task) else { bail!("It is gone") };
                (old.text, old.session) = (text.clone(), session.clone());
                Ok(Reply::Task(old.clone()))
            }),
            Request::MoveTask { task, to } => self.queue(self.project_of(*task)?, |tasks| {
                let Some(from) = tasks.iter().position(|t| t.id == *task) else { bail!("It is gone") };
                let moved = tasks.remove(from);
                tasks.insert((*to).min(tasks.len()), moved);
                Ok(Reply::Ok)
            }),
            Request::RemoveTask { task } => {
                self.queue(self.project_of(*task)?, |tasks| tasks.retain(|t| t.id != *task));
                Ok(Reply::Ok)
            }
            Request::StartFlow { session, start } => self.start_flow(session, start),
            Request::StopFlow { flow: session } => {
                self.snapshot.lock().flows.retain(|f| f.id != *session);
                self.emit(Change::FlowClosed(session.clone()));
                Ok(Reply::Ok)
            }
            Request::DecideChecks { flow: session, how, .. } => self.change_flow(session, |flow| {
                flow.stage = match how {
                    ChecksDecision::Run => Stage::Checking,
                    ChecksDecision::Agent => Stage::Continuing,
                    ChecksDecision::Skip => Stage::Approval,
                };
                flow.reason = (*how == ChecksDecision::Skip).then(|| "The checks were skipped".into());
            }),
            Request::Approve { commits, .. } if commits.iter().any(|c| c.message.contains("Claude")) => {
                bail!("The message of api says “Claude”: change it, or turn the guard off in the settings")
            }
            Request::Approve { flow: session, .. } => {
                self.change_flow(session, |f| f.stage = Stage::Committing)
            }
            Request::Reject { flow: session, .. } => self.change_flow(session, |f| f.stage = Stage::Fixing),
            Request::Diff { path, .. } => Ok(Reply::Text(diff(path.as_deref().unwrap_or_default()))),
            Request::SetConfig { project, config, .. } => {
                if config.checks.iter().flatten().any(|step| step.name == "bad") {
                    bail!("A check can not be called \"bad\"");
                }
                let mut snapshot = self.snapshot.lock();
                let Some(old) = snapshot.projects.iter_mut().find(|p| p.id == *project) else {
                    bail!("There is no such project")
                };
                old.config = config.clone();
                let project: Project = old.clone();
                self.emit(Change::Project(project.clone()));
                Ok(Reply::Project(project))
            }
            Request::StartPlan { plan, .. } => self.change_plan(plan, |plan| {
                plan.status = PlanStatus::Running;
                plan.started_at = Some(now());
                for stage in plan.stages.iter_mut().filter(|stage| stage.status == StageStatus::Cancelled) {
                    stage.status = StageStatus::Pending;
                }
            }),
            Request::CancelPlan { plan, stage, .. } => self.change_plan(plan, |plan| {
                if stage.is_none() {
                    plan.status = PlanStatus::Stopped;
                }
                let of = |s: &&mut PlanStage| stage.as_ref().is_none_or(|id| *id == s.id);
                for stage in plan.stages.iter_mut().filter(|s| s.status != StageStatus::Done).filter(of) {
                    stage.status = StageStatus::Cancelled;
                }
            }),
            Request::RetryPlan { plan, stage: Some(id), .. } => self.change_plan(plan, |plan| {
                for stage in plan.stages.iter_mut() {
                    match stage.status {
                        _ if stage.id == *id => {
                            (stage.status, stage.error) = (StageStatus::Running, None);
                            (stage.started_at, stage.ended_at) = (Some(now()), None);
                        }
                        StageStatus::Blocked => stage.status = StageStatus::Pending,
                        _ => {}
                    }
                }
            }),
            // Step by step, to see how it moves.
            Request::RetryPlan { plan, stage: None, .. } => self.change_plan(plan, |plan| {
                let steps = plan.finish.iter_mut().skip_while(|step| step.state == StepState::Done);
                if let Some(step) = steps.into_iter().next() {
                    (step.state, step.detail) = (StepState::Done, None);
                }
                plan.repos.iter_mut().for_each(|repo| (repo.integrated, repo.problem) = (true, None));
            }),
            Request::SetCriteria { plan, stages, .. } => self.change_plan(plan, |plan| {
                for change in stages {
                    if let Some(old) = plan.spec.stages.iter_mut().find(|old| old.id == change.stage) {
                        old.criteria = change.criteria.clone();
                    }
                }
            }),
            Request::EditStage { plan, stage, .. } => {
                if stage.title.is_empty() {
                    bail!("The stage needs a name");
                }
                self.change_plan(plan, |plan| {
                    if let Some(old) = plan.spec.stages.iter_mut().find(|old| old.id == stage.id) {
                        *old = (**stage).clone();
                    }
                })
            }
            Request::EditPlan { plan, settings, .. } => self.change_plan(plan, |plan| {
                let settings = (**settings).clone();
                plan.spec.max_parallel = settings.max_parallel;
                plan.spec.check_agents = settings.check_agents;
                plan.spec.conflict_agent = settings.conflict_agent;
                plan.spec.finish = settings.finish;
                plan.spec.defaults = settings.defaults;
            }),
            Request::SwitchStage { plan, stage, to, .. } => self.change_plan(plan, |plan| {
                if let Some(old) = plan.spec.stages.iter_mut().find(|old| old.id == *stage) {
                    (old.options.executor, old.options.agent) = (to.executor, to.agent.clone());
                }
            }),
            Request::PlanAgents { stage, .. } => {
                let all = self.snapshot.lock().agents.clone();
                let of = |agent: &Agent| agent.plan.as_ref().is_some_and(|of| of.stage == *stage);
                let mut agents: Vec<_> = all.iter().filter(|agent| of(agent)).cloned().collect();
                if agents.is_empty() {
                    let mut agent = all[2].clone();
                    (agent.id, agent.role) = ("past".into(), "implement".into());
                    agents.push(agent);
                }
                Ok(Reply::Agents(agents))
            }
            Request::StageChanges { .. } => {
                let repos = self.snapshot.lock().flow("approval").map(|flow| flow.repos.clone());
                Ok(Reply::Changes { many: true, repos: repos.unwrap_or_default(), problem: None })
            }
            Request::StageDiff { path, .. } => Ok(Reply::Text(diff(path.as_deref().unwrap_or_default()))),
            Request::CleanPlan { force, .. } => {
                let branch = Kept {
                    repo: "web".into(),
                    branch: "wip/cart-totals-totals-web".into(),
                    commit: Some("8c1f0d2e5b7a99".into()),
                    worktree: None,
                };
                let (kept, lost) = if *force { (vec![], vec![branch]) } else { (vec![branch], vec![]) };
                Ok(Reply::Cleaned(Cleaned { kept, lost }))
            }
            Request::RemovePlan { plan, .. } => {
                self.snapshot.lock().plans.retain(|p| p.id != *plan);
                self.emit(Change::PlanRemoved(plan.clone()));
                Ok(Reply::Cleaned(Cleaned::default()))
            }
            _ => bail!("Not in the demo"),
        }
    }

    fn watch_agent(&self, _: &str, updates: Sender<AgentUpdate>) {
        let entries = serde_json::from_value(transcript()).expect("the demo is valid");
        let _ = updates.try_send(AgentUpdate::Entries(entries));
        // Open for as long as the app runs, like the one of an agent that works.
        std::mem::forget(updates);
    }

    fn restart(&self) -> Result<()> {
        Ok(())
    }

    fn attach(&self, session: &str, size: GridSize, events: Sender<ScreenEvent>) -> Result<Screen> {
        let script = match session {
            "shell" => {
                "printf '\\033[32m➜\\033[0m  api git:(\\033[31mmain\\033[0m) ls\\n'; ls -G /; exec cat"
            }
            _ => concat!(
                "printf '\\033[1m✻ Claude Code\\033[0m\\n\\n\\033[2m> Fix the flaky login test\\033[0m\\n\\n';",
                "printf '\\033[32m●\\033[0m \\033[1mRead\\033[0m(tests/login.rs)\\n  ⎿ Read 84 lines\\n\\n';",
                "printf '\\033[32m●\\033[0m \\033[1mBash\\033[0m(cargo test login)\\n  ⎿ 12 passed\\n\\n';",
                "exec cat"
            ),
        };
        Screen::local(vec!["/bin/sh".into(), "-c".into(), script.into()], size, events)
    }
}

fn diff(path: &str) -> String {
    if path.ends_with(".png") {
        return format!("diff --git a/{path} b/{path}\nBinary files a/{path} and b/{path} differ\n");
    }
    let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    patch.push_str(
        "@@ -12,8 +12,15 @@ pub async fn login(user: &User) -> Result<Session> {
     let store = Store::open()?;
     let known = store.find(user.id)?;
 
-    let session = connect(user).await?;
-    store.save(&session)?;
+    // The first attempt after a deploy often finds a cold cache.
+    let mut attempt = 0;
+    let session = loop {
+        match connect(user).await {
+            Ok(session) => break session,
+            Err(e) if attempt < MAX_RETRIES && e.is_timeout() => attempt += 1,
+            Err(e) => return Err(e.into()),
+        }
+    };
     Ok(session)
 }
 
@@ -48,6 +55,7 @@ impl Store {
     fn save(&self, session: &Session) -> Result<()> {
         let mut file = File::create(&self.path)?;
         file.write_all(&session.encode())?;
+        file.sync_all()?;
         Ok(())
     }
 }
",
    );
    for line in 0..60 {
        if line == 0 {
            patch.push_str("@@ -90,0 +98,60 @@ mod tests {\n");
        }
        patch.push_str(&format!("+    assert_eq!(retries({line}), {}, \"attempt {line}\");\n", line % 3));
    }
    patch
}

fn flows() -> serde_json::Value {
    let ago = |minutes: i64| now() - minutes * 60_000;
    let note = |id: i64, kind: &str, title: &str, body: &str| {
        json!({
            "id": id, "project": 1, "session": null, "agent": null, "author": "review", "kind": kind,
            "title": title, "body": body, "at": ago(5),
        })
    };
    let check = |name: &str, group: usize, agent, state: &str, summary, findings| {
        json!({ "name": name, "group": group, "agent": agent, "state": state, "summary": summary,
            "findings": findings })
    };
    let file = |path: &str, change: &str, added: usize, removed: usize, before: &str| {
        json!({ "path": path, "change": change, "lines": { "added": added, "removed": removed },
            "before": before })
    };
    let mut flows = json!([
        {
            "id": "checking", "session": "checking", "project": 1, "stage": "checking", "revision": 4, "since": ago(1),
            "task": "Paginate the list of orders\n\nThe API already takes `cursor`.", "summary": "Done.",
            "round": 1, "max_rounds": 2, "reason": null, "repos": [],
            "checks": [
                check("review", 0, json!("a1"), "passed", json!("Nothing to say"), json!([])),
                check("security", 0, json!("a2"), "running", json!(null), json!([])),
                check("tests", 1, json!(null), "pending", json!(null), json!([])),
            ],
        },
        {
            "id": "waiting", "session": "waiting", "project": 1, "stage": "stopped", "revision": 2, "since": ago(12),
            "task": "Split the network plan into two applies", "summary": null, "round": 0, "max_rounds": 2,
            "reason": null, "repos": [], "checks": [],
        },
        {
            "id": "approval", "session": "approval", "project": 1, "stage": "approval", "revision": 9, "since": ago(3),
            "task": "Retry the login when the connection times out\n\n- At most **three** attempts\n\
                     - Say in `web` that it is trying again",
            "summary": "The login retries up to three times, only after a timeout. `web` shows *Trying \
                        again…* meanwhile. I also made the store **sync** its file, which was what made \
                        the test flaky.",
            "review": "- The retries wait 2 seconds each: check that is the delay you want.\n- `web` shows *Trying \
                       again…*: that text is new, so it needs a translation.\n- The store syncs its file on every \
                       write: slower, but it was the cause of the flaky test.",
            "round": 2, "max_rounds": 2,
            "reason": "The review still finds a risk after 2 rounds",
            "dismissed": [{
                "id": "R4c81e7", "title": "src/session/store.rs:56 The file is synced on every request",
                "reason": "Only `login` calls `save` (src/login.rs:31), once for each session.",
            }],
            "checks": [
                check("review", 0, json!("a1"), "failed", json!("One risk is still there."), json!([
                    note(1, "nit", "`MAX_RETRIES` could be in the config", ""),
                    note(2, "risk", "A retry can create two sessions",
                        "If the server answers *after* the timeout, the first session stays open:\n\n\
                         ```rust\nErr(e) if e.is_timeout() => attempt += 1,\n```\n\n\
                         Send the same idempotency key in every attempt."),
                    note(3, "info", "The store is written twice", "Once per attempt. It does no harm."),
                ])),
                check("tests", 1, json!("a3"), "passed", json!("Added 2 tests; all 214 pass."), json!([])),
            ],
            "repos": [
                {
                    "root": "/work/storefront/api", "name": "api", "branch": "fix/login-retries",
                    "message": "fix(login): retry when the connection times out\n\n\
                                Up to three times. Reviewed by Claude.",
                    "files": [
                        file("src/login.rs", "modified", 12, 3, "no"),
                        file("src/session/store.rs", "modified", 1, 0, "partly"),
                        file("tests/login_retries.rs", "added", 61, 0, "no"),
                        file("src/legacy/connect_once.rs", "deleted", 0, 38, "no"),
                        file("Cargo.lock", "modified", 4, 4, "yes"),
                        file("notes/todo.md", "added", 9, 0, "yes"),
                    ],
                    "more_files": 0, "made": ["3f1c2aa test(login): show the flaky case"],
                    "traces": [
                        { "place": "message", "text": "Claude" },
                        { "place": { "file": "tests/login_retries.rs" }, "text": "Generated with AI" },
                    ],
                    "commit": null,
                },
                {
                    "root": "/work/storefront/web", "name": "web", "branch": "main",
                    "message": "feat(login): say that it is trying again",
                    "files": [
                        file("src/components/checkout/forms/login/LoginForm.tsx", "modified", 9, 2, "no"),
                        { "path": "public/spinner.png", "change": "added", "lines": null, "before": "no" },
                    ],
                    "more_files": 0, "made": [], "traces": [], "commit": null,
                },
            ],
        },
    ]);
    let of_stage = |stage: &str, at: &str, session| {
        let mut flow = flows[2].clone();
        flow["id"] = json!(format!("cart-totals/{stage}"));
        flow["session"] = session;
        flow["plan"] = json!({ "plan": "cart-totals", "stage": stage });
        (flow["stage"], flow["round"]) = (json!(at), json!(1));
        if at != "approval" {
            (flow["repos"], flow["reason"]) = (json!([]), json!(null));
        }
        if at == "working" {
            flow["checks"] = json!([]);
        }
        flow
    };
    let mut stages = [
        of_stage("docs", "approval", json!(null)),
        of_stage("totals-web", "working", json!("stage")),
        of_stage("endpoint", "checking", json!(null)),
    ];
    let check = |name: &str, group: u32, agent: serde_json::Value, state: &str| {
        json!({ "name": name, "group": group, "agent": agent, "state": state, "summary": null,
            "findings": [], "unread": [], "denied": [] })
    };
    stages[2]["checks"] = json!([
        check("review", 0, json!("p2"), "running"),
        check("tests", 1, json!(null), "passed"),
        check("lint", 1, json!(null), "failed"),
        check("types", 2, json!(null), "pending"),
        check("docs", 2, json!(null), "pending"),
    ]);
    if let Some(all) = flows.as_array_mut() {
        all.extend(stages);
    }
    let review = &mut flows[2]["checks"][0];
    review["unread"] = json!(["web/src/components/checkout/forms/login/LoginForm.tsx"]);
    review["denied"] = json!(["Bash: cargo test login"]);
    flows
}

/// The acceptance criteria of the stages of the demo plans.
fn criteria_of(stage: &str) -> serde_json::Value {
    match stage {
        "model" => json!([
            "Each line of an order has its total in cents",
            "The total of an order is the sum of its lines, rounded once",
        ]),
        "rounding" => {
            json!(["A line rounds half to even, as the invoices do", "A zero price gives a zero total"])
        }
        "endpoint" => {
            json!(["The quote returns the total of every line", "A quote without lines has a total of 0"])
        }
        "totals-web" => json!(["The cart shows the total that the server returns, not its own sum"]),
        "invoices" => json!(["Every invoice has the same total as its order"]),
        "form" => json!([
            "The passkey prompt opens once the email is entered",
            "A wrong passkey shows the same message as a missing one",
            "The session lasts 30 days",
        ]),
        "session" => json!([
            "A signed-in user who opens the page again is not asked for the passkey",
            "Signing out ends the session on every device",
        ]),
        _ => json!([]),
    }
}

/// What checked the criteria of the stages of the demo plans.
fn proofs_of(stage: &str) -> serde_json::Value {
    match stage {
        "model" => json!([
            {"reviewed": {"basis": "src/order.rs: lines are summed, then rounded once"}},
            {"reviewed": {"basis": "src/order.rs: prices are kept in cents"}},
        ]),
        "rounding" => json!([{"reviewed": {"basis": "src/round.rs: uses ties to even"}}, "unverified"]),
        "invoices" => json!([{"unmet": {"why": "3 invoices round differently from their order"}}]),
        _ => json!([]),
    }
}

fn plans() -> serde_json::Value {
    let ago = |minutes: i64| now() - minutes * 60_000;
    let repo = |name: &str, target: &str| {
        json!({ "root": format!("/work/storefront/{name}"), "name": name, "base": "1f2e3d4c", "target": target,
            "pr_base": null, "from": null, "worktree": null, "result": null, "commits": [],
            "integrated": false, "pushed": false, "pr": null, "problem": null })
    };
    let commit = |id: &str, title: &str| json!({ "id": id, "title": title });
    let spec = |name: &str, title: &str, finish, stages| {
        json!({ "name": name, "title": title, "max_parallel": 3, "stages": stages, "finish": finish,
            "defaults": { "on_done": "ask", "checks": [
                [{ "name": "review", "kind": "review", "choice": { "backend": "claude", "model": "claude-sonnet-5-6",
                    "effort": "high" } }],
                [{ "name": "tests", "kind": "tests", "choice": { "backend": "codex" } },
                    { "name": "lint", "kind": "custom", "prompt": "Run the linter", "choice": {} }],
                [{ "name": "types", "kind": "custom", "prompt": "Check the types", "choice": {} },
                    { "name": "docs", "kind": "custom", "prompt": "Check the docs", "choice": {} }],
            ] },
            "description": "The totals of the cart are computed in the browser, and each page rounds them \
                in its own way. After this plan only `api` computes them and `web` shows what it returns." })
    };
    let stage = |id: &str, title: &str, folders: &[&str], after: &[&str], backend: &str| {
        json!({ "id": id, "title": title, "folders": folders, "depends_on": after, "criteria": criteria_of(id),
            "prompt": format!("{title}.\n\n- Keep the public types as they are\n- Say in the summary what \
                you **did not** do"),
            "options": { "executor": if backend == "claude" { "session" } else { "headless" },
                "agent": { "backend": backend } } })
    };
    let state = |id: &str, status: &str, start: Option<i64>, end: Option<i64>| {
        json!({ "id": id, "status": status, "branch": format!("wip/cart-totals-{id}"), "attempt": 1,
            "proofs": proofs_of(id),
            "error": null, "session": null, "agent": null, "started_at": start.map(ago),
            "ended_at": end.map(ago), "repos": start.map(|_| json!({
                "root": "/work/storefront/api", "name": "api", "worktree": "/tmp/w", "declared": true,
                "start": "1f2e3d4c", "since": "1f2e3d4c", "tip": null,
                "commits": if status == "done" { json!([
                    commit("9a8b7c6d5e", "feat(cart): add the totals of an order"),
                    commit("1c2d3e4f5a", "test(cart): cover the rounding of each line"),
                ]) } else { json!([]) } })).into_iter().collect::<Vec<_>>() })
    };
    // A stage that sets its own choice: it waits for the OK of the user once its checks pass.
    let waits_for_ok = |mut stage: serde_json::Value| {
        stage["options"]["on_done"] = json!("ask");
        stage
    };
    let step = |kind: &str, state: &str, detail| json!({ "kind": kind, "state": state, "detail": detail, "agent": null });
    let mut states = vec![
        state("model", "done", Some(58), Some(41)),
        state("rounding", "done", Some(58), Some(49)),
        state("endpoint", "running", Some(38), None),
        state("totals-web", "running", Some(38), None),
        state("invoices", "failed", Some(38), Some(12)),
        state("check", "pending", None, None),
        state("old-code", "blocked", None, None),
        state("docs", "running", Some(10), None),
    ];
    states[3]["session"] = json!("stage");
    states[4]["error"] = json!("The tests still fail after 2 rounds: 3 invoices round differently");
    states[4]["branch"] =
        json!("wip/cart-totals-invoices-use-the-rounding-of-the-invoice-service-everywhere");
    states[2]["agent"] = json!("p1");
    states[0]["agent"] = json!("p3");
    // What a stage that ended kept of its checks, since its flow is closed.
    let kept = |checks: &[(&str, &str)]| {
        json!(
            checks
                .iter()
                .enumerate()
                .map(|(group, (name, state))| json!({ "name": name, "group": group,
            "agent": null, "state": state, "summary": null, "findings": [], "unread": [], "denied": [] }))
                .collect::<Vec<_>>()
        )
    };
    states[0]["checks"] = kept(&[("review", "passed"), ("tests", "passed"), ("lint", "passed")]);
    states[1]["checks"] = kept(&[("review", "passed"), ("tests", "passed")]);
    states[4]["checks"] = kept(&[
        ("review", "passed"),
        ("tests", "failed"),
        ("lint", "failed"),
        ("types", "passed"),
        ("docs", "passed"),
    ]);
    states[2]["warnings"] = json!(["It changed files outside of its folders: infra/variables.tf"]);
    let all = json!(["commit", "merge", "tests", "integrate", "push", "pr", "clean"]);
    let mut check = stage("check", "Everything works together", &[], &["endpoint", "totals-web"], "claude");
    check["kind"] = json!("checkpoint");
    // As long as the ones that agents write: how a stage reads and scrolls shows only with it.
    let mut old_code =
        stage("old-code", "Remove the old totals", &["api", "web"], &["check", "invoices"], "codex");
    old_code["prompt"] = json!(include_str!("demo/old_code_prompt.md"));
    let mut closing = vec![repo("api", "feat/one-search"), repo("web", "feat/one-search")];
    for (ix, repo) in closing.iter_mut().enumerate() {
        repo["result"] = json!(format!("77aa66bb5{ix}"));
        repo["commits"] = json!([
            commit("77aa66bb5", "feat(search): one endpoint for every search"),
            commit("66bb55cc4", "refactor(search): drop the old index"),
        ]);
    }
    closing[1]["problem"] = json!(
        "src/search/index.ts has changes that are not committed, and the plan \
        changes it too. Commit them or put them away, and try again."
    );
    let mut past = vec![repo("api", "main"), repo("web", "main")];
    past.iter_mut().for_each(|repo| repo["integrated"] = json!(true));
    past[0]["pr"] = json!("https://git.example.com/acme/api/pull/41");
    past[0]["pushed"] = json!(true);
    json!([
        {
            "id": "cart-totals", "project": 1, "status": "running", "created_at": ago(60),
            "started_at": ago(58), "ended_at": null, "stages": states,
            "repos": [repo("api", "main"), repo("web", "main")],
            "finish": [step("merge", "pending", json!(null)), step("tests", "pending", json!(null)),
                step("integrate", "pending", json!(null)), step("push", "pending", json!(null)),
                step("pr", "pending", json!(null)), step("clean", "pending", json!(null))],
            "spec": spec("cart-totals", "Compute the totals of the cart in the server", all.clone(), json!([
                stage("model", "Add the totals to the model of an order", &["api"], &[], "claude"),
                stage("rounding", "Decide how a line is rounded", &["api"], &[], "codex"),
                waits_for_ok(stage("endpoint", "Return the totals in the quote", &["api"], &["model", "rounding"], "codex")),
                stage("totals-web", "Show the totals that api returns", &["web"], &["model"], "claude"),
                stage("invoices", "Use the same totals in the invoices", &["api", "web"], &["rounding"],
                    "codex"),
                check,
                old_code,
                stage("docs", "Describe the totals in the docs", &["api"], &[], "claude"),
            ])),
        },
        {
            "id": "one-search", "project": 1, "status": "closing", "created_at": ago(300),
            "started_at": ago(290), "ended_at": null,
            "stages": [state("api", "done", Some(290), Some(260)), state("web", "done", Some(260), Some(31))],
            "repos": closing,
            "finish": [step("merge", "done", json!("2 branches in api and 1 in web")),
                step("tests", "done", json!("All 214 tests pass")),
                step("integrate", "failed", json!("web has changes that would be lost, so neither api nor \
                    web moved")),
                step("push", "pending", json!(null)), step("pr", "pending", json!(null)),
                step("clean", "pending", json!(null))],
            "spec": spec("one-search", "One endpoint for every search", all, json!([
                stage("api", "Join the two indexes", &["api"], &[], "claude"),
                stage("web", "Use the new endpoint", &["web"], &["api"], "codex"),
            ])),
        },
        {
            "id": "login", "project": 2, "status": "draft", "created_at": ago(8), "started_at": null,
            "ended_at": null, "stages": [
                state("form", "pending", None, None),
                state("session", "pending", None, None),
                state("audit", "pending", None, None),
            ],
            "repos": [repo("better-code", "main")],
            "finish": [step("merge", "pending", json!(null)), step("integrate", "pending", json!(null))],
            "spec": spec("login", "Sign in with a passkey", json!(["commit", "merge", "integrate"]), json!([
                stage("form", "Ask for the passkey", &[], &[], "claude"),
                stage("session", "Keep the session", &[], &["form"], "claude"),
                stage("audit", "Log each sign-in", &[], &["session"], "claude"),
            ])),
        },
        {
            "id": "past", "project": 1, "status": "done", "created_at": ago(3000), "started_at": ago(2990),
            "ended_at": ago(2800), "stages": [state("one", "done", Some(2990), Some(2900))], "repos": past,
            "finish": [step("merge", "done", json!(null)), step("integrate", "done", json!(null))],
            "spec": spec("past", "Move the images to the new bucket", json!(["commit", "merge", "integrate"]),
                json!([stage("one", "Copy the images", &["api"], &[], "claude")])),
        },
    ])
}

fn transcript() -> serde_json::Value {
    json!([
        { "at": 0, "kind": "brief", "role": "implement",
            "text": "Move the totals to the server\n\nThe client must only show what `api` returns." },
        { "at": 0, "kind": "text", "text": "I start with **where the totals are computed** today." },
        { "at": 0, "kind": "tool", "id": "1", "name": "Bash", "summary": "rg -n total web/src",
            "input": "rg -n total web/src" },
        { "at": 0, "kind": "tool_result", "id": "1", "error": false,
            "output": "web/src/cart.ts:14: const total = lines.reduce(sum)\nweb/src/cart.ts:31: return total" },
        { "at": 0, "kind": "phase", "text": "Tests" },
        { "at": 0, "kind": "tool", "id": "2", "name": "Bash", "summary": "pnpm test checkout",
            "input": "pnpm test checkout" },
        { "at": 0, "kind": "tool_result", "id": "2", "error": true, "output": "1 failed: rounds per line" },
        { "at": 0, "kind": "note", "text": "Asked: which rounding is right?" },
        { "at": 0, "kind": "text",
            "text": "What fails:\n\n| Case | Before | After |\n|---|---|---|\n| 3 × 0.335 | 1.02 | 1.01 |\n\n```ts\nconst total = round(sum(lines))\n```" },
        { "at": 0, "kind": "tool", "id": "3", "name": "Edit", "summary": "api/src/totals.ts", "input": "" },
    ])
}

/// Puts the changes over the settings, key by key.
fn merge(settings: &mut serde_json::Value, changes: &serde_json::Value) {
    match (settings, changes) {
        (serde_json::Value::Object(old), serde_json::Value::Object(new)) => {
            for (key, value) in new {
                merge(old.entry(key.clone()).or_insert(serde_json::Value::Null), value);
            }
        }
        (old, new) => *old = new.clone(),
    }
}

fn snapshot() -> serde_json::Value {
    let ago = |minutes: i64| now() - minutes * 60_000;
    let folder = |id: i64, alias: &str, path: &str, primary: bool| json!({ "id": id, "alias": alias, "path": path, "repo": path, "primary": primary });
    let session = |id: &str, project: i64, folder: i64, title: &str, kind: &str, status, live| {
        json!({
            "id": id, "project": project, "folder": folder, "kind": kind, "name": null, "title": title,
            "cwd": "/work", "status": status, "claude_id": null, "started_at": ago(95),
            "ended_at": ago(40), "live": live,
        })
    };
    let agent = |id: &str,
                 project: i64,
                 session: &str,
                 role: &str,
                 title: &str,
                 backend: &str,
                 status,
                 doing| {
        json!({
            "id": id, "project": project, "session": session, "role": role, "title": title, "cwd": "/work",
            "backend": backend, "model": null, "effort": null, "status": status, "doing": doing,
            "started_at": ago(9), "ended_at": null,
        })
    };
    let plan_agent = |id: &str, stage: &str, role: &str, backend: &str, status, doing| {
        let mut agent = agent(id, 1, "", role, "Return the totals in the quote", backend, status, doing);
        (agent["model"], agent["effort"]) = match backend {
            "codex" => (json!("gpt-5-codex"), json!("high")),
            _ => (json!("claude-opus-5-6"), json!("medium")),
        };
        if id == "p3" {
            // The model that the backend reported, which the agent did not ask for.
            (agent["model"], agent["used_model"]) = (json!(null), json!("claude-opus-5-6"));
        }
        agent["session"] = json!(null);
        agent["plan"] = json!({ "plan": "cart-totals", "stage": stage });
        agent
    };
    let of_stage = |mut work: serde_json::Value| {
        work["plan"] = json!({ "plan": "cart-totals", "stage": "totals-web" });
        work
    };
    let running = || json!("running");
    let task = |id: i64, session, text: &str| json!({ "id": id, "project": 1, "session": session, "text": text, "created_at": ago(50) });
    json!({
        "seq": 1,
        "tasks": [
            task(1, json!(null), "Show the shipping cost before the payment\n\nIt comes in `quote.shipping`, \
                in cents. Without a quote, say “Calculated at the next step”."),
            task(2, json!("working"), "Remove the old login page"),
            task(3, json!(null), "Cache the product images for a day"),
            task(4, json!(null), "Update the README of infra with the new subnets, the load balancer and how \
                to apply the plan in two steps without downtime, including what to look at in the dashboard \
                while it runs and whom to call if something goes wrong"),
        ],
        "flows": flows(),
        "plans": plans(),
        "projects": [
            { "id": 1, "name": "storefront", "created_at": 0, "folders": [
                folder(10, "api", "/work/storefront/api", true),
                folder(11, "web", "/work/storefront/web", false),
                folder(12, "infra", "/work/storefront/infra", false),
            ] },
            { "id": 2, "name": "better-code", "created_at": 0, "folders": [
                folder(20, "better-code", "/work/better-code", true),
            ] },
        ],
        "agents": [
            agent("a1", 1, "working", "implement", "Move the totals to the server", "codex", json!("running"),
                json!("Bash: pnpm test checkout")),
            agent("a2", 1, "working", "review", "Review the login retries", "claude",
                json!({ "stalled": { "reason": "usage_limit", "detail": "Resets at 18:00" } }), json!(null)),
            plan_agent("p1", "endpoint", "implement", "codex", json!("done"), json!(null)),
            plan_agent("p2", "endpoint", "review", "claude", json!("running"), json!("Read: src/quote.rs")),
            plan_agent("p3", "model", "implement", "claude", json!("done"), json!(null)),
            // The session of a stage delegated it.
            of_stage(agent("p4", 1, "stage", "tests", "Write the cases of the totals", "claude",
                json!("running"), json!("Edit: src/totals.test.ts"))),
            agent("a3", 2, "idle", "docs", "Describe the new settings", "opencode", json!("done"), json!(null)),
        ],
        "questions": [
            {
                "id": 1, "project": 1, "session": "working", "agent": "a1", "asked_at": ago(3),
                "text": "The totals are rounded **per line** in `web` and **per order** in `api`. Which one is right?",
                "choices": { "options": ["Per line, as the invoices do", "Per order", "Keep both and show a warning"],
                    "recommended": 0, "many": false },
            },
            {
                "id": 2, "project": 2, "session": "idle", "agent": null, "asked_at": ago(20),
                "text": "What should the release be called?", "choices": null,
            },
        ],
        "sessions": [
            session("working", 1, 10, "✳ Fix the flaky login test", "claude", running(),
                json!({ "state": "working", "since": ago(2), "tool": "Bash: cargo test login" })),
            session("permission", 1, 11, "✳ Migrate the checkout to the new API", "claude", running(),
                json!({ "state": "permission", "since": ago(4), "permission": {
                    "id": 1, "tool": "Bash", "summary": "pnpm add @acme/payments@3 && pnpm build",
                    "can_remember": true } })),
            session("waiting", 1, 12, "✳ Review the Terraform plan", "claude", running(),
                json!({ "state": "waiting", "since": ago(12), "message":
                    "The plan adds two subnets and replaces the load balancer. Replacing it means about \
                     a minute of downtime. Should I split it into two applies so that the new one is \
                     healthy before the old one goes away?" })),
            of_stage(session("stage", 1, 11, "✳ Show the totals that api returns", "claude", running(),
                json!({ "state": "working", "since": ago(1), "tool": "Edit: src/cart/Totals.tsx",
                    "model": "claude-sonnet-5-6" }))),
            session("checking", 1, 11, "✳ Paginate the orders", "claude", running(),
                json!({ "state": "waiting", "since": ago(1), "message": "Done." })),
            session("approval", 1, 10, "✳ Retry the login", "claude", running(),
                json!({ "state": "waiting", "since": ago(9), "message": "Finished." })),
            session("shell", 1, 10, "~/storefront/api", "shell", running(), json!({ "state": "idle", "since": ago(30) })),
            session("ended", 1, 10, "✳ Update dependencies", "claude", json!({ "ended": { "code": 0 } }),
                json!({ "state": "idle", "since": ago(60) })),
            session("idle", 2, 20, "✳ Write the release notes", "claude", running(),
                json!({ "state": "idle", "since": ago(25) })),
            session("compacting", 2, 20, "✳ Port the daemon to Rust with a very long title that does not fit",
                "claude", running(), json!({ "state": "compacting", "since": ago(1) })),
            session("failed", 2, 20, "make release", "shell", json!({ "ended": { "code": 2 } }),
                json!({ "state": "idle", "since": ago(60) })),
            session("interrupted", 2, 20, "✳ Benchmark the parser", "claude", json!("interrupted"),
                json!({ "state": "idle", "since": ago(60) })),
        ],
    })
}
