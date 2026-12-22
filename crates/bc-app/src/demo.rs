//! `BC_DEMO=1`: made up sessions, to look at the UI without a core.

use std::time::Duration;

use anyhow::{Result, bail};
use async_channel::Sender;
use bc_client::Update;
use bc_proto::{
    Agent, AgentStatus, AgentUpdate, Change, Event, Reply, Request, Session, SessionStatus, Snapshot, now,
};
use bc_term::GridSize;
use parking_lot::Mutex;
use serde_json::json;

use crate::core::Link;
use crate::screen::{Screen, ScreenEvent};

pub struct Demo {
    snapshot: Mutex<Snapshot>,
    updates: Mutex<Option<Sender<Update>>>,
}

impl Demo {
    pub fn new() -> Self {
        let snapshot = serde_json::from_value(snapshot()).expect("the demo is valid");
        Self { snapshot: Mutex::new(snapshot), updates: Mutex::new(None) }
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

    fn emit(&self, change: Change) {
        if let Some(updates) = &*self.updates.lock() {
            let _ = updates.try_send(Update::Event(Event { seq: 0, change }));
        }
    }
}

impl Link for Demo {
    fn watch(&self, updates: Sender<Update>) {
        let _ = updates.try_send(Update::Snapshot(self.snapshot.lock().clone()));
        *self.updates.lock() = Some(updates);
    }

    fn call(&self, request: &Request) -> Result<Reply> {
        std::thread::sleep(Duration::from_millis(50));
        match request {
            Request::GetUi { .. } => Ok(Reply::Value(None)),
            Request::SetUi { .. } | Request::Shutdown { .. } => Ok(Reply::Ok),
            Request::AnswerPermission { session, .. } => self.change(session, |s| {
                s.live =
                    serde_json::from_value(json!({ "state": "working", "since": now() })).expect("valid");
            }),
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
            Request::Backends => Ok(Reply::Backends(serde_json::from_value(json!([
                { "name": "claude", "models": ["opus", "sonnet"], "default_model": "opus",
                    "efforts": [], "default_effort": null },
                { "name": "codex", "models": [], "default_model": null, "efforts": [], "default_effort": null },
            ]))?)),
            Request::RemoveSession { session } => {
                self.snapshot.lock().sessions.retain(|s| s.id != *session);
                self.emit(Change::SessionRemoved(session.clone()));
                Ok(Reply::Ok)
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

fn snapshot() -> serde_json::Value {
    let ago = |minutes: i64| now() - minutes * 60_000;
    let folder = |id: i64, alias: &str, path: &str, primary: bool| json!({ "id": id, "alias": alias, "path": path, "repo": null, "primary": primary });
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
    let running = || json!("running");
    json!({
        "seq": 1,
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
                    "tool": "Bash", "summary": "pnpm add @acme/payments@3 && pnpm build",
                    "can_remember": true } })),
            session("waiting", 1, 12, "✳ Review the Terraform plan", "claude", running(),
                json!({ "state": "waiting", "since": ago(12), "message":
                    "The plan adds two subnets and replaces the load balancer. Replacing it means about \
                     a minute of downtime. Should I split it into two applies so that the new one is \
                     healthy before the old one goes away?" })),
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
