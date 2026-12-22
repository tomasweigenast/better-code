//! The state of the core as the UI sees it, and the way to ask it for things.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use async_channel::Sender;
use bc_client::Update;
use bc_proto::{AgentUpdate, BackendInfo, Reply, Request, Session, Snapshot};
use bc_term::GridSize;
use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::screen::{Screen, ScreenEvent};

/// How the UI reaches the core. Every method may block, except the ones that
/// watch.
pub trait Link: Send + Sync + 'static {
    /// Sends the state and its changes until the receiver is dropped.
    fn watch(&self, updates: Sender<Update>);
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
    link: Arc<dyn Link>,
    _updates: Task<()>,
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
            link,
            _updates: cx.spawn(async move |this: WeakEntity<Self>, cx| {
                while let Ok(update) = updates.recv().await {
                    // Everything that is already here at once: one repaint.
                    let more = std::iter::from_fn(|| updates.try_recv().ok());
                    let all: Vec<_> = std::iter::once(update).chain(more).collect();
                    let applied = this.update(cx, |this, cx| {
                        let epoch = this.epoch;
                        all.into_iter().for_each(|update| this.apply(update));
                        if this.epoch != epoch {
                            this.load_backends(cx);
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

    fn load_backends(&self, cx: &mut Context<Self>) {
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

    pub fn send(request: Request, window: &mut Window, cx: &mut App) {
        Self::perform(request, window, cx, |_, _, _| {});
    }
}

pub fn show_error(error: &anyhow::Error, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(format!("{error:#}")), cx);
}
