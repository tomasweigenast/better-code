//! The state of the core as the UI sees it, and the way to ask it for things.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use async_channel::{Receiver, Sender};
use bc_client::Update;
use bc_proto::{
    AgentUpdate, BackendInfo, Flow, Origin, Project, ProjectConfig, ProjectId, Reply, Request, Session,
    SessionId, Snapshot, Stage,
};
use bc_term::GridSize;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::model::review::Draft;
use crate::names;
use crate::screen::{Screen, ScreenEvent};

/// How the UI reaches the core. Every method may block, except the ones that
/// watch.
pub trait Link: Send + Sync + 'static {
    /// Sends the state and its changes until the receiver is dropped.
    fn watch(&self, updates: Sender<Update>);
    /// The core that runs, of any version, read without starting one.
    fn running(&self) -> Result<bc_client::Running>;
    fn call(&self, request: &Request) -> Result<Reply>;
    fn attach(&self, session: &str, size: GridSize, events: Sender<ScreenEvent>) -> Result<Screen>;
    /// Sends what an agent did and does, until its work is over. The channel
    /// closes without an end if the connection is lost.
    fn watch_agent(&self, agent: &str, updates: Sender<AgentUpdate>);
    /// Stops the core. The watch starts the one of this version.
    fn restart(&self) -> Result<()>;
}

/// The real core, in its own process.
#[derive(Default)]
pub struct CoreLink {
    /// Set when the core was told to end: watching it would start it again.
    stopped: Arc<AtomicBool>,
}

impl Link for CoreLink {
    fn running(&self) -> Result<bc_client::Running> {
        bc_client::running()
    }

    fn watch(&self, updates: Sender<Update>) {
        let stopped = self.stopped.clone();
        bc_client::watch(move |update| {
            !stopped.load(Ordering::Acquire) && updates.send_blocking(update).is_ok()
        });
    }

    fn call(&self, request: &Request) -> Result<Reply> {
        let shutdown = matches!(request, Request::Shutdown { .. });
        if shutdown {
            self.stopped.store(true, Ordering::Release);
        }
        let reply = bc_client::call(request);
        if shutdown && reply.is_err() {
            self.stopped.store(false, Ordering::Release);
        }
        reply
    }

    fn attach(&self, session: &str, size: GridSize, events: Sender<ScreenEvent>) -> Result<Screen> {
        Screen::remote(session, size, events)
    }

    fn watch_agent(&self, agent: &str, updates: Sender<AgentUpdate>) {
        let agent = agent.to_owned();
        let watch = move || -> Result<()> {
            let (_, all) = bc_client::Client::connect_or_start()?.watch_agent(&agent)?;
            for update in all {
                updates.send_blocking(update?)?;
            }
            Ok(())
        };
        // However it fails, the channel closes and whoever reads it retries.
        let run = move || drop(watch());
        std::thread::Builder::new().name("agent-watch".into()).spawn(run).expect("spawning a thread");
    }

    fn restart(&self) -> Result<()> {
        bc_client::stop_core()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Connecting,
    Connected,
    /// It is being retried.
    Lost(SharedString),
    /// The core that runs is not of this version of the app.
    OtherVersion,
}

pub struct Core {
    pub snapshot: Snapshot,
    pub connection: Connection,
    /// Grows with every connection.
    pub epoch: usize,
    /// What can run agents. Asked with every connection.
    pub backends: Vec<BackendInfo>,
    /// The version of the core that runs, as it announced itself.
    pub core_version: Option<String>,
    /// What the core that runs has, read from it when it is not ours.
    pub running: Option<bc_client::Running>,
    /// A newer release than this app, if there is one.
    pub release: Option<crate::updates::Release>,
    /// The last check and the dismissed version, as the core keeps them.
    saved_update: crate::updates::Saved,
    /// Whether the release was asked for in this run of the app.
    update_checked: bool,
    /// The revisions of flows on which the user decided, until they change or
    /// the core refuses it.
    decided: HashSet<(SessionId, u64)>,
    /// What the user changed in the approval of each session. Here, and not in
    /// a tab, so that closing it loses nothing.
    drafts: HashMap<SessionId, Draft>,
    /// The settings of projects that are being saved.
    saving: HashMap<ProjectId, Saving>,
    link: Arc<dyn Link>,
    _updates: Task<()>,
}

/// Changes of the settings of a project that the core does not have yet. They
/// are sent one after the other, because each one brings all the settings.
struct Saving {
    config: ProjectConfig,
    /// Who wants to know how it went.
    asked: Vec<Sender<Result<(), String>>>,
}

struct GlobalCore(Entity<Core>);

impl Global for GlobalCore {}

impl Core {
    /// Connects to the core and makes it the one of the app.
    pub fn start(link: Arc<dyn Link>, cx: &mut App) -> Entity<Self> {
        let (tx, updates) = async_channel::unbounded();
        link.watch(tx);
        let core = cx.new(|cx| Self {
            snapshot: Snapshot::default(),
            connection: Connection::Connecting,
            epoch: 0,
            backends: vec![],
            core_version: None,
            running: None,
            release: None,
            saved_update: Default::default(),
            update_checked: false,
            decided: HashSet::new(),
            drafts: HashMap::new(),
            saving: HashMap::new(),
            link,
            _updates: cx.spawn(async move |this: WeakEntity<Self>, cx| {
                while let Ok(update) = updates.recv().await {
                    // Everything that is already here at once: one repaint.
                    let more = std::iter::from_fn(|| updates.try_recv().ok());
                    let all: Vec<_> = std::iter::once(update).chain(more).collect();
                    let applied = this.update(cx, |this, cx| {
                        let epoch = this.epoch;
                        all.into_iter().for_each(|update| this.apply(update));
                        this.follow_flows();
                        if this.epoch != epoch {
                            this.load_backends(cx);
                        }
                        if this.stale()
                            && (this.epoch != epoch || this.connection == Connection::OtherVersion)
                        {
                            this.load_running(cx);
                        }
                        if this.epoch != epoch && !this.update_checked {
                            this.update_checked = true;
                            this.check_release(cx);
                        }
                        cx.notify();
                    });
                    if applied.is_err() {
                        break;
                    }
                }
            }),
        });
        cx.set_global(GlobalCore(core.clone()));
        core
    }

    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalCore>().0.clone()
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Running { version } => self.core_version = Some(version),
            Update::Snapshot(snapshot) => {
                self.snapshot = snapshot;
                self.connection = Connection::Connected;
                self.epoch += 1;
            }
            Update::Event(event) => self.snapshot.apply(event),
            Update::OtherVersion => self.connection = Connection::OtherVersion,
            Update::Disconnected(reason) => self.connection = Connection::Lost(reason.into()),
        }
    }

    /// Forgets what was about flows that went on.
    fn follow_flows(&mut self) {
        let snapshot = &self.snapshot;
        self.decided.retain(|(id, revision)| snapshot.flow(id).is_some_and(|f| f.revision == *revision));
        self.drafts.retain(|id, _| snapshot.flow(id).is_some_and(|flow| !Draft::is_over(flow)));
        for (id, draft) in &mut self.drafts {
            if snapshot.flow(id).is_some_and(|flow| flow.stage == Stage::Fixing) {
                // It has it already: the next time there is something else to say.
                draft.feedback.clear();
            }
        }
    }

    /// What the user changed in an approval, up to date with it.
    pub fn draft(&mut self, flow: &Flow) -> &mut Draft {
        let draft = self.drafts.entry(flow.id.clone()).or_default();
        draft.update(flow);
        draft
    }

    /// Asks again for the programs that run agents, which the core does not announce.
    pub fn load_backends(&self, cx: &mut Context<Self>) {
        let link = self.link();
        let reply = cx.background_spawn(async move { link.call(&Request::Backends) });
        cx.spawn(async move |this, cx| {
            // Without them there is only less to choose from.
            if let Ok(Reply::Backends(backends)) = reply.await {
                let _ = this.update(cx, |this, cx| {
                    this.backends = backends;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Asks for the core that runs, in the background: what a restart takes.
    pub fn load_running(&self, cx: &mut Context<Self>) {
        let link = self.link();
        let reading = cx.background_spawn(async move { link.running().ok() });
        cx.spawn(async move |this, cx| {
            let running = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.running = running;
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the core that runs is not of this version of the app, while the
    /// app can talk to it or not.
    pub fn stale(&self) -> bool {
        self.connection == Connection::OtherVersion
            || self.core_version.as_deref().is_some_and(|v| v != env!("CARGO_PKG_VERSION"))
    }

    /// What a restart of the core that runs takes away and brings back.
    pub fn impact(&self) -> bc_client::Impact {
        bc_client::impact(self.running.as_ref().and_then(|r| r.state.as_ref()))
    }

    /// Asks for a newer release, at most once a day, if the user wants it.
    fn check_release(&self, cx: &mut Context<Self>) {
        if !self.snapshot.settings.check_updates {
            return;
        }
        let Some(fetcher) = cx.try_global::<crate::updates::Fetcher>().map(|f| f.0.clone()) else { return };
        let link = self.link();
        let checking = cx.background_spawn(async move {
            let saved: crate::updates::Saved = match link.call(&Request::GetUi { key: UPDATES.into() }) {
                Ok(Reply::Value(Some(value))) => serde_json::from_value(value).unwrap_or_default(),
                _ => Default::default(),
            };
            let now =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if !crate::updates::due(&saved, now) {
                return (saved, None);
            }
            // Written first: a check that fails is not repeated until the next day.
            let saved = crate::updates::Saved { checked: now, ..saved };
            if let Ok(value) = serde_json::to_value(&saved) {
                let _ = link.call(&Request::SetUi { key: UPDATES.into(), value });
            }
            let release = fetcher().ok().and_then(|body| crate::updates::parse_release(&body));
            let newer =
                release.filter(|(version, _)| crate::updates::newer(version, env!("CARGO_PKG_VERSION")));
            (saved, newer.map(|(_, release)| release))
        });
        cx.spawn(async move |this, cx| {
            let (saved, release) = checking.await;
            let _ = this.update(cx, |this, cx| {
                this.saved_update = saved;
                if release.is_some() {
                    this.release = release;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The user does not want to hear about this version again.
    pub fn dismiss_release(&mut self, version: String, cx: &mut Context<Self>) {
        self.saved_update.dismissed = Some(version);
        let saved = self.saved_update.clone();
        cx.notify();
        let link = self.link();
        if let Ok(value) = serde_json::to_value(&saved) {
            cx.background_spawn(async move { link.call(&Request::SetUi { key: UPDATES.into(), value }) })
                .detach();
        }
    }

    /// Whether the user dismissed the newer release that there is.
    pub fn release_offered(&self) -> Option<&crate::updates::Release> {
        self.release.as_ref().filter(|r| self.saved_update.dismissed.as_deref() != Some(r.version.as_str()))
    }

    pub fn is_connected(&self) -> bool {
        self.connection == Connection::Connected
    }

    /// Whether the state was received at least once.
    pub fn is_loaded(&self) -> bool {
        self.epoch > 0
    }

    pub fn link(&self) -> Arc<dyn Link> {
        self.link.clone()
    }

    /// Adds a session that a reply brought before its event did.
    pub fn add(&mut self, session: Session, cx: &mut Context<Self>) {
        if self.snapshot.session(&session.id).is_none() {
            self.snapshot.sessions.push(session);
            cx.notify();
        }
    }

    /// Changes a project that a reply brought before its event did.
    fn put(&mut self, project: Project, cx: &mut Context<Self>) {
        if let Some(old) = self.snapshot.projects.iter_mut().find(|p| p.id == project.id) {
            *old = project;
            cx.notify();
        }
    }

    /// The settings of a project, with the changes that are being saved.
    pub fn config(&self, project: ProjectId) -> Option<&ProjectConfig> {
        let saved = || self.snapshot.project(project).map(|project| &project.config);
        self.saving.get(&project).map(|saving| &saving.config).or_else(saved)
    }

    /// Changes the settings of a project, and says when the core has them. If
    /// it refuses them, all the changes that it does not have are lost.
    pub fn configure(
        project: ProjectId,
        change: impl FnOnce(&mut ProjectConfig),
        cx: &mut App,
    ) -> Receiver<Result<(), String>> {
        let (asked, reply) = async_channel::bounded(1);
        Self::global(cx).update(cx, |core, cx| {
            let Some(mut config) = core.config(project).cloned() else { return };
            change(&mut config);
            cx.notify();
            if let Some(saving) = core.saving.get_mut(&project) {
                saving.config = config;
                saving.asked.push(asked);
                return;
            }
            core.saving.insert(project, Saving { config, asked: vec![asked] });
            cx.spawn(async move |this, cx| {
                while let Ok(Some(save)) = this.update(cx, |core, cx| core.save(project, cx)) {
                    let (sent, reply) = save.await;
                    // Fails when the app ends.
                    let _ = this.update(cx, |core, cx| core.saved(project, &sent, reply, cx));
                }
            })
            .detach();
        });
        reply
    }

    fn save(
        &self,
        project: ProjectId,
        cx: &Context<Self>,
    ) -> Option<impl Future<Output = (ProjectConfig, Result<Reply>)> + use<>> {
        let config = self.saving.get(&project)?.config.clone();
        let (link, sent) = (self.link(), config.clone());
        let request = Request::SetConfig { origin: Origin::default(), project, config };
        let reply = cx.background_spawn(async move { link.call(&request) });
        Some(async move { (sent, reply.await) })
    }

    fn saved(
        &mut self,
        project: ProjectId,
        sent: &ProjectConfig,
        reply: Result<Reply>,
        cx: &mut Context<Self>,
    ) {
        let result = match reply {
            Ok(Reply::Project(saved)) => {
                self.put(saved, cx);
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(e) => Err(format!("{e:#}")),
        };
        // It changed again meanwhile: what comes next says how it went.
        if result.is_ok() && self.saving.get(&project).is_some_and(|saving| saving.config != *sent) {
            return;
        }
        for asked in self.saving.remove(&project).into_iter().flat_map(|saving| saving.asked) {
            // Fails when nobody waits for it.
            let _ = asked.try_send(result.clone());
        }
        cx.notify();
    }

    pub fn is_decided(&self, flow: &Flow) -> bool {
        self.decided.contains(&(flow.id.clone(), flow.revision))
    }

    /// Sends what the user decided about a flow: once for each revision,
    /// unless it fails.
    pub fn decide(
        flow: &Flow,
        request: Request,
        window: &mut Window,
        cx: &mut App,
        failed: impl FnOnce(anyhow::Error, &mut Window, &mut App) + 'static,
    ) {
        let decision = (flow.id.clone(), flow.revision);
        let core = Self::global(cx);
        let first = core.update(cx, |core, cx| {
            cx.notify();
            core.decided.insert(decision.clone())
        });
        if !first {
            return;
        }
        let reply = Self::request(request, cx);
        window
            .spawn(cx, async move |cx| {
                let Err(e) = reply.await else { return };
                // Fails when the window was closed: nobody is waiting.
                let _ = cx.update(|window, cx| {
                    core.update(cx, |core, cx| {
                        core.decided.remove(&decision);
                        cx.notify();
                    });
                    failed(e, window, cx);
                });
            })
            .detach();
    }

    /// Sends a request from a background thread.
    pub fn request(request: Request, cx: &App) -> Task<Result<Reply>> {
        let link = Self::global(cx).read(cx).link();
        cx.background_spawn(async move { link.call(&request) })
    }

    /// Sends a request, shows its error if it fails, and else goes on with
    /// its reply.
    pub fn perform(
        request: Request,
        window: &mut Window,
        cx: &mut App,
        done: impl FnOnce(Reply, &mut Window, &mut App) + 'static,
    ) {
        let reply = Self::request(request, cx);
        window
            .spawn(cx, async move |cx| {
                let reply = reply.await;
                // Fails when the window was closed: nobody is waiting.
                let _ = cx.update(|window, cx| match reply {
                    Ok(reply) => done(reply, window, cx),
                    Err(e) => show_error(&e, window, cx),
                });
            })
            .detach();
    }

    /// Replaces the core by the one of this version of the app.
    pub fn restart(window: &mut Window, cx: &mut App) {
        let link = Self::global(cx).read(cx).link();
        let stopped = cx.background_spawn(async move { link.restart() });
        window
            .spawn(cx, async move |cx| {
                if let Err(e) = stopped.await {
                    // Fails when the window was closed.
                    let _ = cx.update(|window, cx| show_error(&e, window, cx));
                }
            })
            .detach();
    }

    /// Restarts the core. When something runs in it that a restart loses, the
    /// user agrees first; with nothing at stake, the restart just happens.
    pub fn ask_restart(window: &mut Window, cx: &mut App) {
        let impact = Self::global(cx).read(cx).impact();
        if impact.loses_work() {
            Self::confirm_restart(impact, window, cx);
        } else {
            Self::restart(window, cx);
        }
    }

    fn confirm_restart(impact: bc_client::Impact, window: &mut Window, cx: &mut App) {
        window.open_alert_dialog(cx, move |alert, _, cx| {
            alert
                .confirm()
                .title("Restart the core?")
                .description(restart_view(&impact, cx))
                .ok_text("Restart")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(|_, window, cx| {
                    Self::restart(window, cx);
                    true
                })
        });
    }

    pub fn send(request: Request, window: &mut Window, cx: &mut App) {
        Self::perform(request, window, cx, |_, _, _| {});
    }
}

/// The key of the UI state with the update check.
const UPDATES: &str = "updates";

/// What a restart does to what runs, as the window shows it: short lines, and
/// the names of what is listed in a list.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// A small label that starts a list.
    Heading(&'static str),
    /// A name in a list.
    Item(String),
    /// What is not listed, counted.
    More(usize),
    /// A sentence.
    Text(String),
}

/// Most names that are listed; the rest are counted.
const LISTED: usize = 5;

/// What a restart takes away and brings back, as notes.
pub fn restart_notes(impact: &bc_client::Impact) -> Vec<Note> {
    if !impact.readable {
        return vec![Note::Text(
            "What the core runs could not be read, so nothing is listed. A restart may end shells and \
             interrupt agents."
                .into(),
        )];
    }
    let mut notes = vec![];
    let list = |notes: &mut Vec<Note>, names: &[String]| {
        notes.extend(names.iter().take(LISTED).cloned().map(Note::Item));
        if names.len() > LISTED {
            notes.push(Note::More(names.len() - LISTED));
        }
    };
    if !impact.claude.is_empty() {
        notes.push(Note::Heading("These Claude sessions come back:"));
        list(&mut notes, &impact.claude);
    }
    if !impact.shells.is_empty() {
        notes.push(Note::Heading("These shells end:"));
        list(&mut notes, &impact.shells);
    }
    if impact.agents > 0 {
        let n = impact.agents;
        let sentence = match n {
            1 => "1 agent at work is interrupted.".to_owned(),
            _ => format!("{n} agents at work are interrupted."),
        };
        notes.push(Note::Text(sentence));
    }
    if impact.stages > 0 {
        let n = impact.stages;
        let sentence = match n {
            1 => "1 plan stage that was running is marked as interrupted: retry it from the plan.".to_owned(),
            _ => format!(
                "{n} plan stages that were running are marked as interrupted: retry them from the plan."
            ),
        };
        notes.push(Note::Text(sentence));
    }
    if notes.is_empty() {
        notes.push(Note::Text("Nothing is running, so nothing is lost.".into()));
    }
    notes
}

/// The notes of a restart, as the window shows them: one quiet bordered group
/// with one left edge. The names are in bold.
pub fn restart_view(impact: &bc_client::Impact, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let rows = restart_notes(impact).into_iter().enumerate().map(|(i, note)| match note {
        // Apart from the group above it, if there is one.
        Note::Heading(label) => {
            let heading = div().when(i > 0, |heading| heading.pt_2());
            heading.text_xs().text_color(muted).child(label).into_any_element()
        }
        Note::Item(name) => h_flex()
            .gap_2()
            .child(div().text_color(muted).child("•"))
            .child(names::stand_out(name.clone(), &[name.as_str()], cx))
            .into_any_element(),
        Note::More(n) => div().pl_4().text_color(muted).child(format!("and {n} more")).into_any_element(),
        Note::Text(text) => div().child(text).into_any_element(),
    });
    div()
        .w_full()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .child(v_flex().gap_1().text_sm().text_left().items_start().w_full().children(rows))
        .into_any_element()
}

pub fn show_error(error: &anyhow::Error, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(format!("{error:#}")), cx);
}
