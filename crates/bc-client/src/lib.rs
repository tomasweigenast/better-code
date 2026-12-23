//! How the app and the CLI talk to the core.

#[cfg(unix)]
pub mod command;
mod remote;
mod restart;

use std::fmt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use bc_proto::{
    Agent, AgentUpdate, Event, Hello, PROTOCOL, Reply, Request, Size, Snapshot, UnixStream, receive, send,
    socket_path,
};

pub use remote::RemoteTerminal;
pub use restart::{Impact, Running, impact, running};

/// The running core speaks another protocol. It has its version.
#[derive(Debug)]
pub struct OtherVersion(pub String);

impl fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let this = env!("CARGO_PKG_VERSION");
        write!(
            f,
            "the running core is version {} and this is {this}: restart it with `bcode core stop`",
            self.0
        )
    }
}

impl std::error::Error for OtherVersion {}

/// The core answered a request with an error. Any other error of a request
/// means that the connection is of no use any more.
#[derive(Debug)]
pub struct Refused(pub String);

impl Refused {
    /// Whether it said so because it is stopping: the next core may accept.
    pub fn stopping(&self) -> bool {
        self.0 == "the core is stopping"
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// One connection. Requests are answered in order, so a slow one delays the
/// next: open another connection for work in parallel.
pub struct Client {
    stream: UnixStream,
    core: Hello,
}

impl Client {
    /// Connects to a running core.
    pub fn connect() -> Result<Self> {
        let client = Self::connect_any()?;
        if client.core.protocol != PROTOCOL {
            bail!(OtherVersion(client.core.version));
        }
        Ok(client)
    }

    /// Connects to a running core even if it speaks another protocol: enough
    /// to know about it and to stop it.
    pub fn connect_any() -> Result<Self> {
        let mut stream = UnixStream::connect(socket_path()).context("the better-code core is not running")?;
        send(&mut stream, &Hello::new())?;
        let core: Hello = receive(&mut stream)?.context("the core closed the connection")?;
        Ok(Self { stream, core })
    }

    /// Waits for a core that went away to be back. Does not start it: whoever
    /// stopped it may want it so. `None` if it is not back by `until`.
    pub fn reconnect(until: Instant) -> Result<Option<Self>> {
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(50));
            match Self::connect() {
                Err(e) if e.is::<OtherVersion>() => return Err(e),
                Err(_) => {}
                client => return client.map(Some),
            }
        }
        Ok(None)
    }

    /// Connects, starting the core first if it is not running.
    pub fn connect_or_start() -> Result<Self> {
        if let Ok(client) = Self::connect() {
            return Ok(client);
        }
        // Reports a protocol mismatch instead of starting a second core.
        if UnixStream::connect(socket_path()).is_ok() {
            return Self::connect();
        }
        start_core()?;
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match Self::connect() {
                Ok(client) => return Ok(client),
                Err(e) if Instant::now() > end => {
                    let log = bc_proto::home().join("core.log");
                    return Err(e.context(format!("the core did not start; see {}", log.display())));
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn stream_mut(&mut self) -> &mut UnixStream {
        &mut self.stream
    }

    pub fn core(&self) -> &Hello {
        &self.core
    }

    /// Sends a request and waits for its reply. An error reply is an `Err`.
    pub fn request(&mut self, request: &Request) -> Result<Reply> {
        send(&mut self.stream, request)?;
        self.receive_reply()
    }

    fn receive_reply(&mut self) -> Result<Reply> {
        match receive(&mut self.stream)?.context("the core closed the connection")? {
            Reply::Error(message) => Err(Refused(message).into()),
            reply => Ok(reply),
        }
    }

    /// Receives the state and then its changes, on the calling thread, until
    /// the connection ends or `on_update` returns false.
    pub fn subscribe(mut self, mut on_update: impl FnMut(Update) -> bool) -> Result<()> {
        let running = Update::Running { version: self.core.version.clone() };
        if !on_update(running) {
            return Ok(());
        }
        let Reply::Snapshot(snapshot) = self.request(&Request::Subscribe)? else { bail!("unexpected reply") };
        let mut seq = snapshot.seq;
        if !on_update(Update::Snapshot(snapshot)) {
            return Ok(());
        }
        while let Some(event) = receive::<Event>(&mut self.stream)? {
            if event.seq != seq + 1 {
                bail!("missed events");
            }
            seq = event.seq;
            if !on_update(Update::Event(event)) {
                return Ok(());
            }
        }
        bail!("the core closed the connection")
    }

    /// Turns the connection into a session's terminal; [`bc_proto::Frame`]s
    /// follow in both directions.
    pub fn attach(mut self, session: &str, size: Size) -> Result<UnixStream> {
        match self.request(&Request::Attach { session: session.into(), size })? {
            Reply::Ok => Ok(self.stream),
            _ => bail!("unexpected reply"),
        }
    }

    /// Follows an agent: who it is, and its updates until the one that ends
    /// its work or an error, which is the last item.
    pub fn watch_agent(mut self, agent: &str) -> Result<(Agent, impl Iterator<Item = Result<AgentUpdate>>)> {
        let Reply::Agent(agent) = self.request(&Request::WatchAgent { agent: agent.into() })? else {
            bail!("unexpected reply")
        };
        let mut over = false;
        let updates = std::iter::from_fn(move || {
            if over {
                return None;
            }
            let update = receive(&mut self.stream).and_then(|u| u.context("the core closed the connection"));
            over = matches!(update, Err(_) | Ok(AgentUpdate::End { .. }));
            Some(update)
        });
        Ok((*agent, updates))
    }

    fn into_stream(self) -> UnixStream {
        self.stream
    }
}

pub enum Update {
    /// The running core, before its state: its version and protocol. It is
    /// the same protocol, or the window would not have connected.
    Running {
        version: String,
    },
    /// The whole state: at first and after every reconnection.
    Snapshot(Snapshot),
    Event(Event),
    /// The connection was lost; it is being retried.
    Disconnected(String),
    /// Nothing works until the running core, of another version, is stopped.
    /// It is being retried.
    OtherVersion,
}

/// Keeps a subscription alive on its own thread, starting the core when it is
/// not running, until `on_update` returns false.
pub fn watch(mut on_update: impl FnMut(Update) -> bool + Send + 'static) {
    let run = move || {
        let mut wait = Duration::from_millis(100);
        loop {
            let mut stopped = false;
            let result = Client::connect_or_start().and_then(|client| {
                client.subscribe(|update| {
                    wait = Duration::from_millis(100);
                    stopped = !on_update(update);
                    !stopped
                })
            });
            if stopped {
                return;
            }
            if let Err(e) = result {
                let update = match e.is::<OtherVersion>() {
                    true => Update::OtherVersion,
                    false => Update::Disconnected(format!("{e:#}")),
                };
                if !on_update(update) {
                    return;
                }
            }
            thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_secs(5));
        }
    };
    thread::Builder::new().name("core-watch".into()).spawn(run).expect("spawning a thread");
}

/// Sends one request on its own connection.
pub fn call(request: &Request) -> Result<Reply> {
    Client::connect_or_start()?.request(request)
}

/// Stops the running core, of whatever version, so that the next connection
/// starts the one that goes with this program. Its sessions of Claude continue
/// there.
pub fn stop_core() -> Result<()> {
    Client::connect_any()?.request(&Request::Shutdown { force: true })?;
    Ok(())
}

/// The `bcode` program that goes with this one: in the same directory. Another
/// `bcode` in the PATH could be of another version, or of another program.
///
/// The executable is resolved first: when this runs through the `bcode` link of
/// the command, the directory of the link is not the one of the app.
pub fn bc_program() -> Result<PathBuf> {
    let this = std::env::current_exe()?;
    let this = std::fs::canonicalize(&this).unwrap_or(this);
    let program = this.with_file_name(if cfg!(windows) { "bcode.exe" } else { "bcode" });
    anyhow::ensure!(program.is_file(), "{} is missing: install better-code again", program.display());
    Ok(program)
}

/// Starts `bcode core` detached from this process. Harmless if one is running:
/// the second one notices and exits.
fn start_core() -> Result<()> {
    let program = bc_program()?;
    let mut command = Command::new(&program);
    command.arg("core").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.current_dir(std::env::home_dir().unwrap_or_else(|| "/".into()));
    // A session of its own, without our terminal: the login shell that the
    // core runs would take the foreground from us.
    // SAFETY: setsid can be called between fork and exec.
    #[cfg(unix)]
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().with_context(|| format!("starting {}", program.display()))?;
    // Reaped if it ends before we do.
    thread::spawn(move || child.wait());
    Ok(())
}
