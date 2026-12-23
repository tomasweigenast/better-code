//! `bcode core`: running, looking at and stopping the core.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bc_client::Client;
use bc_proto::{PROTOCOL, Reply, Request, UnixStream, home, socket_path};

use crate::args::Core;
use crate::output::print;

pub fn run(command: Option<Core>) -> Result<()> {
    match command {
        None => bc_core::run(),
        Some(Core::Guard) => {
            bc_agents::guard(std::io::stdin().lock());
            Ok(())
        }
        Some(Core::Status) => status(),
        Some(Core::Stop { force }) => stop(force),
    }
}

fn status() -> Result<()> {
    let mut client = Client::connect_any()?;
    let core = client.core();
    print(&format!("pid       {}\nversion   {}\nfolder    {}\n", core.pid, core.version, home().display()))?;
    if let Some(notice) = bc_proto::home_notice() {
        print(&format!("notice    {notice}\n"))?;
    }
    if core.protocol != PROTOCOL {
        return print("this bcode can't talk to it; replace it with `bcode core stop`\n");
    }
    let Reply::Snapshot(snapshot) = client.request(&Request::Snapshot)? else { bail!("unexpected reply") };
    let running = snapshot.sessions.iter().filter(|s| s.running()).count();
    let working = snapshot.agents.iter().filter(|a| a.active()).count();
    print(&format!(
        "sessions  {running} running, {} ended\nagents    {working} working\n",
        snapshot.sessions.len() - running
    ))
}

fn stop(force: bool) -> Result<()> {
    if UnixStream::connect(socket_path()).is_err() {
        return print("the core is not running\n");
    }
    // Any version: this is how one that is too old gets replaced.
    match Client::connect_any()?.request(&Request::Shutdown { force }) {
        Ok(Reply::Ok) => {}
        Ok(_) => bail!("unexpected reply"),
        Err(e) if force => return Err(e),
        Err(e) => bail!("{e:#}; end them first, or stop it even so with --force"),
    }
    // So that a `bcode` that comes next starts a new core, not talks to this one.
    let end = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(socket_path()).is_ok() {
        if Instant::now() > end {
            bail!("the core is still running after 10 seconds; see {}", home().join("core.log").display());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}
