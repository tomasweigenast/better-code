//! The window as a person uses it, over a core that only remembers what it
//! was asked.

#[cfg(unix)]
mod command_line;
mod core_update;
mod criteria;
mod memory;
mod plans;
mod questions;
mod review;
mod review_window;
mod seen;
mod settings;
mod sizes;
mod sound;
mod telegram;
mod updates;
mod usage;
mod workflow;

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use async_channel::Sender;
use bc_client::Update;
use bc_proto::{
    Activity, Agent, AgentStatus, AgentUpdate, Change, Choices, Cleaned, Entry, Event, Permission, Project,
    Question, Reply, RepoChanges, Request, Session, SessionKind, SessionStatus, Snapshot, StallReason, What,
};
use bc_term::{Emulator, GridSize, Palette};
use gpui_kit::component::WindowExt;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext, ElementId, Entity, TestAppContext, Window, WindowAppearance, WindowOptions,
    px, size,
};
use parking_lot::Mutex;
use serde_json::{Value, json};

use crate::agent_panel::AgentPanel;
use crate::appearance::{self, Choice};
use crate::core::{Connection, Core, Link};
use crate::fakes::{ConfigStore, Ledger, MemoryStore, TelegramBot};
use crate::memory_panel::MemoryPanel;
use crate::menus::{NewShell, UseDarkAppearance};
use crate::model::tests::{agent, project, question, session};
use crate::plan_panel::PlanPanel;
use crate::review_panel::ReviewPanel;
use crate::screen::{Screen, ScreenEvent};
use crate::session_panel::SessionPanel;
use crate::settings_panel::{Page, SettingsPanel};
use crate::tasks_panel::TasksPanel;
use crate::workspace::Workspace;

#[derive(Default)]
struct Fake {
    updates: Mutex<Option<Sender<Update>>>,
    requests: Mutex<Vec<Value>>,
    typed: Arc<Mutex<Vec<u8>>>,
    attached: Mutex<Vec<(String, Sender<ScreenEvent>)>>,
    layout: Mutex<Option<Value>>,
    /// The UI keys that have their own tests: the sizes that are kept.
    sizes: Mutex<std::collections::HashMap<String, Value>>,
    /// The check of the release, as the core keeps it.
    release_check: Mutex<Option<Value>>,
    appearance: Mutex<Option<Value>>,
    /// Whether terminals are dark, every time that the core was told.
    colors: Mutex<Vec<bool>>,
    /// The state, if it arrives before there is a window.
    early: Mutex<Option<Snapshot>>,
    /// The transcripts that are being read.
    watched: Mutex<Vec<(String, Sender<AgentUpdate>)>>,
    /// The core that runs, when it is not the one of this version.
    running: Mutex<Option<bc_client::Running>>,
    /// What every request but the ones about the layout fails with.
    error: Mutex<Option<String>>,
    /// The changes of every file.
    diff: Mutex<String>,
    /// What there is of every stage of a plan.
    agents: Mutex<Vec<Agent>>,
    changes: Mutex<Vec<RepoChanges>>,
    cleaned: Mutex<Cleaned>,
    /// What the memory of the project is, as the core keeps it.
    memory: Mutex<MemoryStore>,
    /// What the work cost.
    ledger: Mutex<Ledger>,
    /// The prompts, presets and backends.
    config: Mutex<ConfigStore>,
    /// The remote control, as Telegram answers it.
    telegram: Mutex<TelegramBot>,
}

impl Link for Fake {
    fn running(&self) -> Result<bc_client::Running> {
        self.running.lock().clone().ok_or_else(|| anyhow::anyhow!("no core"))
    }

    fn watch(&self, updates: Sender<Update>) {
        *self.updates.lock() = Some(updates);
    }

    fn call(&self, request: &Request) -> Result<Reply> {
        match request {
            Request::GetUi { key } if key == "layout" => {
                return Ok(Reply::Value(self.layout.lock().clone()));
            }
            Request::SetUi { key, value } if key == "layout" => {
                *self.layout.lock() = Some(value.clone());
                return Ok(Reply::Ok);
            }
            Request::Backends | Request::Prompts | Request::Presets => {
                if let Some(reply) = self.config.lock().handle(request) {
                    return reply;
                }
            }
            Request::GetUi { key } if self::sizes::KEYS.contains(&key.as_str()) => {
                return Ok(Reply::Value(self.sizes.lock().get(key).cloned()));
            }
            Request::SetUi { key, value } if self::sizes::KEYS.contains(&key.as_str()) => {
                self.sizes.lock().insert(key.clone(), value.clone());
                return Ok(Reply::Ok);
            }
            Request::GetUi { key } if key == "updates" => {
                return Ok(Reply::Value(self.release_check.lock().clone()));
            }
            Request::SetUi { key, value } if key == "updates" => {
                *self.release_check.lock() = Some(value.clone());
                return Ok(Reply::Ok);
            }
            Request::GetUi { .. } | Request::SetUi { .. } | Request::SetColors { .. } => {}
            _ => self.requests.lock().push(serde_json::to_value(request)?),
        }
        if let Some(error) = &*self.error.lock() {
            bail!("{error}");
        }
        Ok(match request {
            Request::GetUi { .. } => Reply::Value(self.appearance.lock().clone()),
            Request::SetUi { value, .. } => {
                *self.appearance.lock() = Some(value.clone());
                Reply::Ok
            }
            Request::SetColors { dark } => {
                self.colors.lock().push(*dark);
                Reply::Ok
            }
            Request::StartSession(start) => {
                let bc_proto::Place::Folder(folder) = start.place else { bail!("Not a folder") };
                let mut session = session("new", folder / 10, Activity::Idle);
                session.folder = folder;
                session.kind = start.kind;
                Reply::Session(Box::new(session))
            }
            Request::CreateProject { name, .. } => Reply::Project(project(9, name, &["a"])),
            Request::SetConfig { project: id, config, .. } => {
                Reply::Project(Project { config: config.clone(), ..project(*id, "one", &["solo"]) })
            }
            Request::Memory { action, .. } => {
                let mut memory = self.memory.lock();
                let before = memory.summary().revision;
                let reply = memory.handle(action.clone(), bc_proto::now())?;
                if memory.summary().revision != before {
                    let change = Change::Memory(memory.summary());
                    self.update(Update::Event(Event { seq: 1, change }));
                }
                reply
            }
            Request::SetPrompt { .. } | Request::SetBackend { .. } => {
                self.config.lock().handle(request).unwrap_or(Ok(Reply::Ok))?
            }
            Request::Usage { filter, by } => {
                Reply::Usage(self.ledger.lock().report(filter, *by, bc_proto::now()))
            }
            Request::Telegram { action, .. } => {
                if let Some(error) = &*self.error.lock() {
                    bail!("{error}");
                }
                let mut bot = self.telegram.lock();
                let reply = bot.handle(action);
                let status = bot.status();
                drop(bot);
                self.change(Change::Telegram(status));
                return reply;
            }
            Request::Diff { .. } | Request::StageDiff { .. } => Reply::Text(self.diff.lock().clone()),
            Request::PlanAgents { .. } => Reply::Agents(self.agents.lock().clone()),
            Request::StageChanges { .. } => {
                Reply::Changes { many: true, repos: self.changes.lock().clone(), problem: None }
            }
            Request::CleanPlan { force, .. } => {
                let mut cleaned = self.cleaned.lock().clone();
                if *force {
                    cleaned.lost = std::mem::take(&mut cleaned.kept);
                }
                Reply::Cleaned(cleaned)
            }
            _ => Reply::Ok,
        })
    }

    fn watch_agent(&self, agent: &str, updates: Sender<AgentUpdate>) {
        self.watched.lock().push((agent.into(), updates));
    }

    fn restart(&self) -> Result<()> {
        self.requests.lock().push(json!("restart"));
        Ok(())
    }

    fn attach(&self, session: &str, size: GridSize, events: Sender<ScreenEvent>) -> Result<Screen> {
        if let Some(error) = &*self.error.lock() {
            bail!("{error}");
        }
        self.attached.lock().push((session.into(), events));
        Ok(Screen::Fake(Box::new(Mutex::new(Emulator::new(size, Palette::DARK, 0))), self.typed.clone()))
    }
}

impl Fake {
    fn update(&self, update: Update) {
        self.updates.lock().as_ref().unwrap().try_send(update).unwrap();
    }

    fn change(&self, change: Change) {
        self.update(Update::Event(Event { seq: 1, change }));
    }

    fn session(&self, session: Session) {
        self.change(Change::Session(Box::new(session)));
    }

    /// The requests since the last time.
    fn asked(&self) -> Vec<Value> {
        std::mem::take(&mut *self.requests.lock())
    }

    fn colors(&self) -> Vec<bool> {
        std::mem::take(&mut *self.colors.lock())
    }

    fn typed(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.typed.lock())).unwrap()
    }

    fn attached(&self) -> Vec<String> {
        self.attached.lock().iter().map(|(id, _)| id.clone()).collect()
    }
}

struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    link: Arc<Fake>,
}

impl<'a> Ui<'a> {
    /// A window whose core has not answered yet.
    async fn new(cx: &'a mut TestAppContext, link: Arc<Fake>) -> Self {
        cx.update(|cx| {
            crate::init(link.clone(), cx);
            // Nothing takes time, except in the tests about that.
            cx.set_reduce_motion(true);
        });
        if let Some(snapshot) = link.early.lock().take() {
            link.update(Update::Snapshot(snapshot));
            cx.run_until_parked();
        }
        let options = WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                origin: Default::default(),
                size: size(px(1200.), px(800.)),
            })),
            ..Default::default()
        };
        let (window, workspace) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
            })
            .await
            .unwrap();
        let mut ui = Self { cx, window, workspace, link };
        ui.settle();
        ui
    }

    /// A project with one folder (1) and one with two (2).
    async fn with(cx: &'a mut TestAppContext, sessions: Vec<Session>) -> Self {
        let mut ui = Self::new(cx, Arc::default()).await;
        ui.snapshot(sessions);
        ui
    }

    fn snapshot(&mut self, sessions: Vec<Session>) {
        let projects: Vec<Project> = vec![project(1, "one", &["solo"]), project(2, "two", &["api", "web"])];
        self.link.update(Update::Snapshot(Snapshot { projects, sessions, ..Snapshot::default() }));
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.update_window(self.window, |_, window, cx| window.render_frame(cx)).unwrap();
        }
    }

    fn wait(&mut self, millis: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(millis));
        self.settle();
    }

    fn act<R>(&mut self, f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| f(window, cx)).unwrap();
        self.settle();
        result
    }

    fn show_settings(&mut self, page: Page) {
        let workspace = self.workspace.clone();
        self.act(|window, cx| workspace.update(cx, |w, cx| w.show_settings(page, window, cx)));
    }

    /// From now on changes take their time.
    fn move_things(&mut self) {
        self.act(|_, cx| cx.set_reduce_motion(false));
    }

    fn dark(&mut self) -> bool {
        self.act(|_, cx| appearance::palette(cx).is_dark())
    }

    fn terminal<R>(&mut self, f: impl FnOnce(&Emulator) -> R) -> R {
        self.cx.read(|cx| {
            let workspace = self.workspace.read(cx);
            let id = workspace.current(cx).unwrap();
            f(&workspace.panel::<SessionPanel>(id, cx).unwrap().read(cx).view(cx).terminal.lock())
        })
    }

    fn terminal_dark(&mut self) -> bool {
        self.terminal(|t| t.palette().is_dark())
    }

    fn terminal_size(&mut self) -> GridSize {
        self.terminal(Emulator::size)
    }

    fn click(&mut self, id: &'static str) {
        self.act(|window, cx| window.click(element(window, id), cx));
    }

    fn press(&mut self, key: &str) {
        self.act(|window, cx| window.press(key, cx));
    }

    fn input(&mut self, text: &str) {
        self.act(|window, cx| window.input(text, cx));
    }

    /// Chooses the item of an open menu that is so many steps down.
    fn choose(&mut self, steps: usize) {
        (0..steps).for_each(|_| self.press("down"));
        self.press("enter");
    }

    fn sees(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.try_find(element(window, id)).is_some())
    }

    /// Turns the wheel over `id` by `down` pixels and draws the frame after it.
    fn wheel_over(&mut self, id: &'static str, down: f32) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                let wheel = gpui_kit::ScrollEvent {
                    position: window.find(ElementId::from(id)).bounds().center(),
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-down))),
                    ..Default::default()
                };
                window.dispatch_event(gpui_kit::InputEvent::to_platform_input(wheel), cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    /// Scrolls `scroller` in steps until `target` is drawn. Rows that are off
    /// screen are not built, so a row further down needs this first. It stops
    /// after a fixed number of steps, so a target that never comes fails.
    fn scroll_until_drawn(&mut self, scroller: &'static str, target: &'static str) {
        for _ in 0..200 {
            if self.sees(target) {
                return;
            }
            self.wheel_over(scroller, 1_000.);
        }
        assert!(self.sees(target), "{target} is never drawn");
    }

    fn value(&mut self, id: &'static str) -> Option<String> {
        self.act(|window, _| window.find(element(window, id)).value().map(|v| v.to_string()))
    }

    fn label(&mut self, id: &'static str) -> Option<String> {
        self.act(|window, _| window.find(element(window, id)).label().map(|v| v.to_string()))
    }

    fn disabled(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.find(element(window, id)).disabled().unwrap_or_default())
    }

    /// The tabs in order, with the current one between brackets.
    fn tabs(&mut self) -> String {
        self.cx.read(|cx| {
            let workspace = self.workspace.read(cx);
            let current = workspace.current(cx);
            let names = workspace.panels(cx).into_iter().map(|id| {
                let panel = workspace.panel::<SessionPanel>(id, cx);
                let settings = || workspace.panel::<SettingsPanel>(id, cx).map(|_| "settings".to_owned());
                let name = panel.map(|p| p.read(cx).session_id().clone()).or_else(settings);
                let agent = || workspace.panel::<AgentPanel>(id, cx).map(|p| p.read(cx).agent_id().clone());
                let tasks = || {
                    workspace
                        .panel::<TasksPanel>(id, cx)
                        .map(|p| format!("tasks-{}", p.read(cx).project_id()))
                };
                let review = || {
                    workspace.panel::<ReviewPanel>(id, cx).map(|p| format!("review-{}", p.read(cx).flow_id()))
                };
                let plan =
                    || workspace.panel::<PlanPanel>(id, cx).map(|p| format!("plan-{}", p.read(cx).plan_id()));
                let memory = || {
                    workspace
                        .panel::<MemoryPanel>(id, cx)
                        .map(|p| format!("memory-{}", p.read(cx).project_id()))
                };
                let name = name.or_else(agent).or_else(tasks).or_else(review).or_else(plan).or_else(memory);
                let name = name.unwrap_or("inbox".into());
                if current == Some(id) { format!("[{name}]") } else { name }
            });
            names.collect::<Vec<_>>().join(" ")
        })
    }

    fn groups(&mut self) -> usize {
        self.cx.read(|cx| {
            let workspace = self.workspace.read(cx);
            let groups = workspace.panels(cx).into_iter().filter_map(|id| workspace.group_of(id, cx));
            groups.map(|(node, ..)| node.as_u64()).collect::<std::collections::HashSet<_>>().len()
        })
    }
}

/// `tasks-1` is also the first one of the `tasks`.
fn element(window: &Window, id: &'static str) -> ElementId {
    let number = id.rsplit_once('-').and_then(|(name, n)| Some((name, n.parse::<u64>().ok()?)));
    match number {
        Some(id) if window.try_find(id).is_some() => id.into(),
        _ => id.into(),
    }
}

fn idle(id: &str, project: i64) -> Session {
    session(id, project, Activity::Idle)
}

fn ended(id: &str) -> Session {
    Session { status: SessionStatus::Ended { code: 3 }, ..idle(id, 1) }
}

fn stalled(id: &str) -> Agent {
    let status = AgentStatus::Stalled { reason: StallReason::UsageLimit, detail: String::new() };
    agent(id, Some("a"), status)
}

/// With three options, of which the second is recommended.
fn choice(id: i64, many: bool) -> Question {
    let options = ["red", "green", "blue"].map(Into::into).to_vec();
    Question { choices: Some(Choices { options, recommended: 1, many }), ..question(id, Some("a"), None) }
}

fn asks(id: &str, can_remember: bool) -> Session {
    let mut session = session(id, 1, Activity::Permission);
    session.live.permission =
        Some(Permission { id: 1, tool: "Bash".into(), summary: "ls".into(), can_remember });
    session
}

#[gpui_kit::test]
async fn keys_go_to_the_terminal_and_shortcuts_to_the_app(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1), idle("c", 1)]).await;
    ui.click("session-a");
    ui.click("session-b");
    ui.click("session-c");
    assert_eq!(ui.tabs(), "a b [c]");
    assert_eq!(ui.link.attached(), ["a", "b", "c"]);

    for key in ["ctrl-d", "ctrl-k", "ctrl-w", "escape", "tab"] {
        ui.press(key);
    }
    assert_eq!(ui.link.typed(), "\x04\x0b\x17\x1b\t");

    ui.press("cmd-1");
    assert_eq!(ui.tabs(), "[a] b c");
    ui.press("cmd-shift-]");
    assert_eq!(ui.tabs(), "a [b] c");
    ui.press("cmd-shift-[");
    ui.press("cmd-shift-[");
    assert_eq!(ui.tabs(), "a b [c]");
    ui.press("cmd-9");
    assert_eq!(ui.tabs(), "a b [c]");
    // The tab that takes its place takes the focus too.
    ui.press("cmd-w");
    assert_eq!(ui.tabs(), "a [b]");
    assert_eq!(ui.link.typed(), "");
    ui.press("x");
    assert_eq!(ui.link.typed(), "x");
    assert!(ui.link.asked().is_empty(), "closing a tab must not touch its session");
}

#[gpui_kit::test]
async fn sessions_start_in_the_current_project(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.press("cmd-t");
    let asked = ui.link.asked();
    assert_eq!(asked[0]["place"], json!({ "folder": 10 }));
    assert_eq!(asked[0]["kind"], "claude");
    assert_eq!(ui.tabs(), "a [new]");
}

#[gpui_kit::test]
async fn a_project_with_several_folders_asks_which(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 2)]).await;
    ui.click("session-a");
    ui.press("cmd-shift-t");
    assert!(ui.link.asked().is_empty());
    ui.press("enter");
    let asked = ui.link.asked();
    assert_eq!(asked[0]["place"], json!({ "folder": 20 }), "the primary one is the default");
    assert_eq!(asked[0]["kind"], "shell");

    ui.press("cmd-t");
    ui.press("down");
    ui.press("enter");
    assert_eq!(ui.link.asked()[0]["place"], json!({ "folder": 21 }));
}

#[gpui_kit::test]
async fn splitting_starts_a_shell_beside(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 2), idle("b", 2)]).await;
    ui.click("session-a");
    ui.click("session-b");
    ui.press("cmd-1");
    ui.press("cmd-d");
    let asked = ui.link.asked();
    assert_eq!(asked[0]["place"], json!({ "folder": 20 }), "the folder is the fallback");
    assert_eq!(asked[0]["beside"], "a", "the shell starts where that session works");
    assert_eq!(asked[0]["kind"], "shell");
    assert_eq!(ui.groups(), 2);
    assert_eq!(ui.tabs(), "a b [new]");
    // The other group still shows the tab it was split from.
    ui.press("cmd-w");
    assert_eq!(ui.tabs(), "[a] b");
}

#[gpui_kit::test]
async fn splitting_below_names_the_session_too(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 2)]).await;
    ui.click("session-a");
    ui.press("cmd-shift-d");
    let asked = ui.link.asked();
    assert_eq!(asked[0]["place"], json!({ "folder": 20 }));
    assert_eq!(asked[0]["beside"], "a");
    assert_eq!(asked[0]["kind"], "shell");
}

#[gpui_kit::test]
async fn a_new_shell_names_no_session(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.act(|window, cx| window.dispatch_action(Box::new(NewShell), cx));
    let asked = ui.link.asked();
    assert_eq!(asked[0]["place"], json!({ "folder": 10 }));
    assert_eq!(asked[0]["kind"], "shell");
    assert!(asked[0].get("beside").is_none(), "{}", asked[0]);
}

#[gpui_kit::test]
async fn tabs_follow_the_sessions(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1)]).await;
    ui.click("session-a");
    ui.click("session-b");
    // An event that repeats what is known moves nothing.
    ui.link.session(idle("a", 1));
    ui.settle();
    assert_eq!(ui.tabs(), "a [b]");
    ui.link.change(Change::SessionRemoved("b".into()));
    ui.settle();
    assert_eq!(ui.tabs(), "[a]");
    ui.link.change(Change::SessionRemoved("a".into()));
    ui.settle();
    assert_eq!(ui.tabs(), "");
    assert!(ui.sees("empty-claude"));
}

#[gpui_kit::test]
async fn an_ended_session_keeps_its_tab_and_runs_again(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    assert!(!ui.sees("resume"));
    ui.link.session(ended("a"));
    ui.settle();
    assert_eq!(ui.tabs(), "[a]");
    assert_eq!(ui.link.attached(), ["a"], "its last screen stays");
    ui.click("resume");
    assert_eq!(ui.link.asked()[0]["op"], "resume");
    ui.link.session(Session { started_at: 7, ..idle("a", 1) });
    ui.settle();
    assert_eq!(ui.link.attached(), ["a", "a"]);
    assert!(!ui.sees("resume"));
}

#[gpui_kit::test]
async fn an_ended_session_without_a_screen_can_be_resumed(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![ended("a")]).await;
    *ui.link.error.lock() = Some("There is no screen".into());
    ui.click("session-a");
    assert!(ui.sees("resume"));
    *ui.link.error.lock() = None;
    ui.click("resume");
    ui.link.session(Session { started_at: 7, ..idle("a", 1) });
    ui.settle();
    assert_eq!(ui.link.attached(), ["a"]);
    ui.link.session(ended("a"));
    ui.settle();
    ui.click("close");
    assert_eq!(ui.tabs(), "");
}

#[gpui_kit::test]
async fn terminals_attach_again_when_the_core_is_back(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    // The two connections break on their own, the terminal's first.
    let events = ui.link.attached.lock()[0].1.clone();
    events.try_send(ScreenEvent::Lost).unwrap();
    ui.settle();
    ui.link.update(Update::Disconnected("The core ended".into()));
    ui.wait(2000);
    assert_eq!(ui.link.attached(), ["a"], "there is nothing to attach to");
    assert_eq!(ui.tabs(), "[a]");
    let lost = ui.cx.read(|cx| Core::global(cx).read(cx).connection.clone());
    assert_eq!(lost, Connection::Lost("The core ended".into()));

    ui.snapshot(vec![idle("a", 1)]);
    ui.wait(2000);
    assert_eq!(ui.link.attached(), ["a", "a"]);
    ui.press("y");
    assert_eq!(ui.link.typed(), "y", "the focus is still in the terminal");
}

#[gpui_kit::test]
async fn a_failed_attach_is_retried_with_the_next_connection(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    *ui.link.error.lock() = Some("Not now".into());
    ui.click("session-a");
    *ui.link.error.lock() = None;
    ui.link.session(idle("a", 1));
    ui.settle();
    assert!(ui.link.attached().is_empty());
    ui.snapshot(vec![idle("a", 1)]);
    assert_eq!(ui.link.attached(), ["a"]);
}

#[gpui_kit::test]
async fn the_inbox_answers_permissions(cx: &mut TestAppContext) {
    let sessions = vec![asks("a", true), asks("b", false), session("c", 1, Activity::Waiting)];
    let mut ui = Ui::with(cx, sessions).await;
    ui.click("inbox");
    assert_eq!(ui.tabs(), "[inbox]");
    assert!(ui.sees("always-a") && !ui.sees("always-b") && !ui.sees("allow-c"));

    ui.click("always-a");
    let answer = |id: &str, answer: &str| json!({ "op": "answer_permission", "session": id, "permission": 1, "answer": answer });
    assert_eq!(ui.link.asked(), [answer("a", "allow_always")]);
    // Until the core says that the dialog is gone, there is no second answer.
    assert!(ui.disabled("deny-a"));
    ui.click("deny-b");
    assert_eq!(ui.link.asked(), [answer("b", "deny")]);

    // The next dialog of the same session can be answered.
    let mut next = asks("a", true);
    next.live.since = 50;
    ui.link.session(next);
    ui.settle();
    ui.click("allow-a");
    assert_eq!(ui.link.asked(), [answer("a", "allow")]);

    ui.click("open-c");
    assert_eq!(ui.tabs(), "inbox [c]");
}

#[gpui_kit::test]
async fn a_new_question_can_be_answered_while_the_old_one_leaves(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![asks("a", true), asks("b", false)]).await;
    ui.click("inbox");
    ui.move_things();
    ui.click("allow-a");
    assert_eq!(ui.link.asked().len(), 1);
    let mut next = asks("a", true);
    next.live.since = 50;
    ui.link.session(next);
    ui.settle();
    ui.wait(60);
    assert!(ui.sees("allow-a-1-leaving") && ui.disabled("allow-a-1-leaving"));
    assert!(!ui.disabled("allow-a"));
    ui.wait(1000);
    assert!(!ui.sees("allow-a-1-leaving"));
    ui.click("allow-a");
    assert_eq!(ui.link.asked().len(), 1);

    // The last ones leave before the empty state comes.
    ui.link.session(idle("a", 1));
    ui.link.session(idle("b", 1));
    ui.settle();
    ui.wait(60);
    assert!(ui.sees("wait-b-1-leaving"));
    ui.wait(1000);
    assert!(!ui.sees("wait-b-1-leaving"));
}

#[gpui_kit::test]
async fn terminals_change_their_size_once_when_the_sidebar_slides(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.move_things();
    let before = ui.terminal_size();
    ui.act(|_, cx| cx.dispatch_action(&crate::menus::ToggleSidebar));
    let mut sizes = vec![before];
    for _ in 0..10 {
        sizes.push(ui.terminal_size());
        ui.wait(40);
    }
    sizes.dedup();
    assert_eq!(sizes.len(), 2, "{sizes:?}");
    assert!(sizes[1].cols > before.cols);
}

#[gpui_kit::test]
async fn the_window_and_the_terminals_follow_the_system(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    assert_eq!((ui.dark(), ui.terminal_dark()), (false, false));
    assert_eq!(ui.link.colors(), [false]);
    ui.act(|_, cx| appearance::system_changed(WindowAppearance::Dark, cx));
    assert_eq!((ui.dark(), ui.terminal_dark()), (true, true));
    assert_eq!(ui.link.colors(), [true]);
    // The same again changes nothing.
    ui.act(|_, cx| appearance::system_changed(WindowAppearance::VibrantDark, cx));
    assert!(ui.link.colors().is_empty());
    assert_eq!(*ui.link.appearance.lock(), None, "nobody chose");
}

#[gpui_kit::test]
async fn a_chosen_appearance_wins_and_is_saved(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 1)]).await;
    ui.click("session-a");
    ui.click("session-b");
    ui.link.colors();
    ui.act(|_, cx| cx.dispatch_action(&UseDarkAppearance));
    assert!(ui.dark() && ui.terminal_dark());
    assert_eq!(ui.link.colors(), [true]);
    assert_eq!(*ui.link.appearance.lock(), Some(json!("dark")));
    // Also the terminal that was hidden meanwhile.
    ui.click("session-a");
    assert!(ui.terminal_dark());

    ui.act(|_, cx| {
        appearance::system_changed(WindowAppearance::Dark, cx);
        appearance::system_changed(WindowAppearance::Light, cx);
    });
    assert!(ui.dark());
    // Many at once: the core ends with the last one.
    ui.act(|_, cx| {
        for choice in [Choice::Light, Choice::Dark, Choice::System] {
            appearance::choose(choice, cx);
        }
    });
    assert!(!ui.dark());
    assert_eq!(ui.link.colors().last(), Some(&false));
    assert_eq!(*ui.link.appearance.lock(), Some(json!("system")));
}

#[gpui_kit::test]
async fn the_settings_are_in_the_window(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.link.colors();
    ui.click("settings");
    assert_eq!(ui.tabs(), "a [settings]");
    ui.click("theme-dark");
    assert!(ui.dark());
    assert_eq!(ui.link.colors(), [true]);
    ui.click("theme-light");
    assert!(!ui.dark());

    // Again, from anywhere: the same tab.
    ui.click("session-a");
    ui.press("cmd-,");
    assert_eq!(ui.tabs(), "a [settings]");
    ui.show_settings(Page::Projects);
    ui.click("rename-project-2");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    ui.press("escape");
    assert!(!ui.act(|window, cx| window.has_active_dialog(cx)));
    ui.click("delete-project-1");
    // Enter is not enough to delete something.
    ui.press("enter");
    assert!(ui.link.asked().is_empty());
    ui.click("delete-project-1");
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!({ "op": "delete_project", "project": 1 })]);
    for page in [Page::Shortcuts, Page::About, Page::General] {
        ui.show_settings(page);
    }
    assert!(ui.sees("theme-dark"));

    // It comes back with the layout, and closes like any other.
    ui.wait(1000);
    assert!(ui.link.layout.lock().as_ref().unwrap().to_string().contains("settings"));
    ui.press("cmd-w");
    assert_eq!(ui.tabs(), "[a]");
}

#[gpui_kit::test]
async fn the_settings_open_without_a_core(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.click("settings");
    assert_eq!(ui.tabs(), "[settings]");
    assert!(ui.sees("theme-dark"));
}

#[gpui_kit::test]
async fn a_core_of_another_version_is_replaced(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.link.update(Update::OtherVersion);
    ui.settle();
    // What it runs is not known: the user agrees first.
    ui.click("restart-core");
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!("restart")]);
    ui.snapshot(vec![idle("a", 1)]);
    assert!(!ui.sees("restart-core"));
    // It can also happen while the window is open.
    ui.link.update(Update::OtherVersion);
    ui.settle();
    ui.click("restart-core");
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!("restart")]);
}

#[gpui_kit::test]
async fn every_shortcut_of_the_settings_works(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    let missing = ui.act(|window, _| {
        let all = crate::menus::shortcuts().into_iter().flat_map(|(_, actions)| actions);
        let missing =
            all.filter(|(_, action)| Kbd::global_binding_for_action(action.as_ref(), window).is_none());
        missing.map(|(label, _)| label).collect::<Vec<_>>()
    });
    assert!(missing.is_empty(), "{missing:?}");
}

#[gpui_kit::test]
async fn the_saved_appearance_returns(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.appearance.lock() = Some(json!("dark"));
    let mut ui = Ui::new(cx, link).await;
    assert!(!ui.dark());
    ui.snapshot(vec![]);
    assert!(ui.dark());
    assert_eq!(ui.link.colors(), [true]);
    // Another core may not know it.
    ui.snapshot(vec![]);
    assert_eq!(ui.link.colors(), [true]);
}

#[gpui_kit::test]
async fn an_appearance_chosen_without_a_core_is_saved_later(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    *link.appearance.lock() = Some(json!("light"));
    let mut ui = Ui::new(cx, link).await;
    ui.act(|_, cx| appearance::choose(Choice::Dark, cx));
    assert!(ui.dark());
    *ui.link.error.lock() = Some("Not now".into());
    ui.snapshot(vec![]);
    assert_eq!(*ui.link.appearance.lock(), Some(json!("light")));
    *ui.link.error.lock() = None;
    ui.snapshot(vec![]);
    assert!(ui.dark());
    assert_eq!(*ui.link.appearance.lock(), Some(json!("dark")));
}

#[gpui_kit::test]
async fn a_refused_answer_is_shown_and_can_be_sent_again(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![asks("a", true)]).await;
    *ui.link.error.lock() = Some("The dialog is gone".into());
    ui.click("inbox");
    ui.click("allow-a");
    assert_eq!(ui.act(|window, cx| window.notifications(cx).len()), 1);
    assert!(!ui.disabled("allow-a"));
}

#[gpui_kit::test]
async fn notifies_what_starts_to_wait(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("old", 1, Activity::Waiting), idle("a", 1), idle("b", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-a");
    let shown = |ui: &mut Ui| ui.cx.shown_system_notifications().len();
    assert_eq!(shown(&mut ui), 0, "it waited before the app started");
    ui.link.session(session("a", 1, Activity::Waiting));
    ui.settle();
    assert_eq!(shown(&mut ui), 0, "it is being looked at");
    ui.link.session(asks("b", true));
    ui.settle();
    assert_eq!(shown(&mut ui), 1);
    ui.link.session(asks("b", true));
    ui.settle();
    assert_eq!(shown(&mut ui), 1);
}

#[gpui_kit::test]
async fn a_new_project_needs_a_name_and_a_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ["web", "api"].map(|name| dir.path().join(name));
    paths.iter().for_each(|path| std::fs::create_dir(path).unwrap());
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "").unwrap();

    let mut ui = Ui::with(cx, vec![]).await;
    ui.click("new-project");
    ui.act(|window, cx| window.input("mine", cx));
    assert!(ui.disabled("commit"));
    ui.press("enter");
    assert!(ui.sees("project-error"));
    assert!(ui.link.asked().is_empty());
    ui.press("escape");
    assert!(!ui.sees("project-name"));

    // As when folders are dropped on the window.
    let dropped = [paths.to_vec(), vec![file]].concat();
    ui.act(|window, cx| crate::project_dialog::open(dropped, window, cx));
    assert!(ui.sees("project-error"), "the file was ignored");
    assert_eq!(ui.value("project-name").as_deref(), Some("web"));
    ui.act(|window, cx| window.click(("down", 0usize), cx));
    assert_eq!(ui.value("project-name").as_deref(), Some("api"));

    *ui.link.error.lock() = Some("That name is taken".into());
    ui.press("enter");
    assert!(ui.sees("project-error"), "the dialog stays, to try another name");
    *ui.link.error.lock() = None;
    ui.link.asked();
    ui.click("commit");
    let folders = json!([{ "path": paths[1], "alias": null }, { "path": paths[0], "alias": null }]);
    assert_eq!(ui.link.asked(), [json!({ "op": "create_project", "name": "api", "folders": folders })]);
    assert!(!ui.sees("project-name"));
}

#[gpui_kit::test]
async fn a_written_name_does_not_follow_the_folders(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::with(cx, vec![]).await;
    ui.act(|window, cx| crate::project_dialog::open(vec![dir.path().into()], window, cx));
    ui.act(|window, cx| window.input(" mine", cx));
    let written = ui.value("project-name");
    ui.act(|window, cx| window.click(("remove", 0usize), cx));
    assert_eq!(ui.value("project-name"), written);
}

#[gpui_kit::test]
async fn shortcuts_do_nothing_under_a_dialog(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.click("session-a");
    ui.press("cmd-k");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    ui.press("cmd-w");
    ui.press("cmd-t");
    assert_eq!(ui.tabs(), "[a]");
    assert!(ui.link.asked().is_empty());
    ui.press("escape");
    ui.press("z");
    assert_eq!(ui.link.typed(), "z", "the focus goes back to the terminal");
}

#[gpui_kit::test]
async fn the_palette_finds_commands(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.press("cmd-k");
    ui.act(|window, cx| window.input("inbox", cx));
    ui.press("enter");
    assert_eq!(ui.tabs(), "[inbox]");
}

#[gpui_kit::test]
async fn the_layout_is_saved_and_restored(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    {
        let mut ui = Ui::new(cx, link.clone()).await;
        ui.snapshot(vec![idle("a", 1), idle("b", 1), idle("c", 1)]);
        ui.click("session-a");
        ui.click("session-b");
        ui.click("inbox");
        ui.click("session-c");
        ui.press("cmd-2");
        ui.press("cmd-d");
        ui.wait(1000);
        assert_eq!(ui.tabs(), "a b inbox c [new]");
    }
    assert!(link.layout.lock().is_some());
    // Another window, as after starting the app again; b is gone meanwhile.
    let sessions = vec![idle("a", 1), idle("c", 1), idle("new", 1)];
    let projects = vec![project(1, "one", &["solo"])];
    *link.early.lock() = Some(Snapshot { projects, sessions, ..Snapshot::default() });
    let mut ui = Ui::new(cx, link).await;
    assert_eq!(ui.groups(), 2);
    assert_eq!(ui.tabs(), "a [inbox] c new");
}

#[gpui_kit::test]
async fn says_what_to_do_when_there_is_nothing(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx, Arc::default()).await;
    assert!(!ui.sees("empty-new-project"));
    ui.link.update(Update::Snapshot(Snapshot::default()));
    ui.settle();
    ui.click("empty-new-project");
    assert!(ui.sees("project-name"));
    ui.press("escape");
    // Without a project there is nowhere to start a session.
    ui.press("cmd-t");
    assert!(ui.sees("project-name"));
}

#[gpui_kit::test]
async fn a_shell_runs_again_and_claude_resumes(cx: &mut TestAppContext) {
    let shell = Session { kind: SessionKind::Shell, ..ended("s") };
    let mut ui = Ui::with(cx, vec![shell, ended("c")]).await;
    ui.click("session-s");
    assert_eq!(ui.label("resume").as_deref(), Some("Run again"));
    ui.click("session-c");
    assert_eq!(ui.label("resume").as_deref(), Some("Resume"));
}

fn answered(question: i64, answer: Value) -> Value {
    let mut all = json!({ "selected": [], "other": "", "notes": {}, "text": "" });
    all.as_object_mut().unwrap().extend(answer.as_object().unwrap().clone());
    json!({ "op": "answer", "question": question, "answer": all })
}

#[gpui_kit::test]
async fn what_the_agent_recommends_is_one_click_away(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Question(choice(1, false)));
    ui.settle();
    ui.click("inbox");
    ui.click("answer-1");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "selected": [1] }))]);
    // One answer is enough, until the core closes it.
    assert!(ui.disabled("answer-1") && ui.disabled("dismiss-1"));
    ui.link.change(Change::QuestionClosed(1));
    ui.settle();
    assert!(!ui.sees("answer-1"));
}

#[gpui_kit::test]
async fn one_option_or_something_else(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Question(choice(1, false)));
    ui.link.change(Change::Question(choice(2, false)));
    ui.settle();
    ui.click("inbox");
    ui.click("option-1-0");
    ui.click("answer-1");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "selected": [0] }))]);

    ui.click("other-2");
    assert!(ui.disabled("answer-2"), "it is empty");
    ui.act(|window, cx| window.input("pink", cx));
    // Enter answers.
    ui.press("enter");
    assert_eq!(ui.link.asked(), [answered(2, json!({ "other": "pink" }))]);
}

#[gpui_kit::test]
async fn several_options_and_a_comment(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Question(choice(1, true)));
    ui.settle();
    ui.click("inbox");
    ui.click("option-1-1");
    assert!(ui.disabled("answer-1"), "nothing is chosen");
    ui.click("option-1-2");
    ui.click("option-1-0");
    ui.click("comment-1");
    ui.act(|window, cx| window.input("not at night", cx));
    ui.click("answer-1");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "selected": [0, 2], "text": "not at night" }))]);
}

#[gpui_kit::test]
async fn a_question_without_options_takes_text(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Question(question(1, None, None)));
    ui.settle();
    ui.click("inbox");
    assert!(ui.disabled("answer-1") && !ui.sees("comment-1"));
    ui.click("answer-text-1");
    ui.act(|window, cx| window.input("v2", cx));
    // What is typed survives other changes.
    ui.link.session(asks("a", false));
    ui.settle();
    *ui.link.error.lock() = Some("Not now".into());
    ui.click("answer-1");
    assert_eq!(ui.link.asked(), [answered(1, json!({ "text": "v2" }))]);
    assert!(!ui.disabled("answer-1"), "it failed: it can be tried again");
    *ui.link.error.lock() = None;
    ui.click("dismiss-1");
    assert_eq!(ui.link.asked(), [json!({ "op": "dismiss_question", "question": 1 })]);
}

#[gpui_kit::test]
async fn the_inbox_has_the_agents_that_can_not_go_on(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Agent(Box::new(stalled("x"))));
    ui.settle();
    ui.click("inbox");
    ui.click("stop-agent-x");
    assert_eq!(ui.link.asked(), [json!({ "op": "stop_agent", "agent": "x" })]);
    ui.click("switch-agent-x");
    // The first backend has models; the second one is an item by itself.
    ui.press("down");
    ui.press("down");
    ui.press("enter");
    let choice = json!({ "backend": "codex", "model": null, "effort": null });
    assert_eq!(ui.link.asked(), [json!({ "op": "switch_agent", "agent": "x", "choice": choice })]);
    ui.link.change(Change::Agent(Box::new(agent("x", Some("a"), AgentStatus::Running))));
    ui.settle();
    assert!(!ui.sees("wait-agent-x"));
}

#[gpui_kit::test]
async fn an_agent_has_a_tab_with_what_it_does(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Agent(Box::new(agent("x", Some("a"), AgentStatus::Running))));
    ui.settle();
    ui.click("agent-x");
    ui.click("agent-x");
    assert_eq!(ui.tabs(), "[x]");
    let watched = |ui: &Ui| ui.link.watched.lock().len();
    assert_eq!(watched(&ui), 1);

    let entry = |what| Entry { at: 0, what };
    let (id, name) = ("1".to_owned(), "Bash".to_owned());
    let call = What::Tool { id: id.clone(), name, summary: "make".into(), input: "make all".into() };
    let entries = vec![entry(What::Text { text: "Hi".into() }), entry(call)];
    let send = |ui: &mut Ui, update| {
        ui.link.watched.lock().last().unwrap().1.try_send(update).unwrap();
        ui.settle();
    };
    send(&mut ui, AgentUpdate::Entries(entries.clone()));
    assert_eq!(ui.label("line-1").as_deref(), Some("Bash make"));
    ui.click("line-1");
    let result = What::ToolResult { id, output: "ok".into(), error: false };
    send(&mut ui, AgentUpdate::Entries(vec![entry(result)]));
    assert!(ui.sees("line-1") && !ui.sees("line-2"), "the result goes with its call");

    // The connection is lost: it starts again, without repeating anything.
    ui.link.watched.lock().clear();
    ui.settle();
    ui.wait(1100);
    assert_eq!(watched(&ui), 1);
    send(&mut ui, AgentUpdate::Entries(entries));
    assert!(ui.sees("line-1") && !ui.sees("line-3"));

    let done = agent("x", Some("a"), AgentStatus::Done);
    send(&mut ui, AgentUpdate::End { agent: Box::new(done.clone()), answer: Some("Hi".into()) });
    ui.link.watched.lock().clear();
    ui.link.change(Change::Agent(Box::new(done)));
    ui.settle();
    ui.wait(1100);
    assert_eq!(watched(&ui), 0, "there is nothing else to read");
    // It is not among the ones that work any more.
    assert!(!ui.sees("agent-x") && ui.sees("finished-a") && !ui.sees("agent-stop"));

    ui.link.change(Change::AgentRemoved("x".into()));
    ui.settle();
    assert_eq!(ui.tabs(), "");
}

#[gpui_kit::test]
async fn an_agent_goes_to_its_session(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.link.change(Change::Agent(Box::new(stalled("x"))));
    ui.settle();
    ui.click("agent-x");
    ui.click("agent-stop");
    assert_eq!(ui.link.asked(), [json!({ "op": "stop_agent", "agent": "x" })]);
    ui.click("agent-owner");
    assert_eq!(ui.tabs(), "x [a]");
}
