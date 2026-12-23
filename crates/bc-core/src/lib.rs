//! The background process that owns sessions and data. Clients talk to it
//! through a socket; it is the only one that opens the database.

mod agents;
mod changes;
mod claude;
mod config;
mod core;
mod env;
mod flow;
mod git;
mod live;
mod log;
mod memory;
mod notes;
mod otel;
mod permission;
mod plans;
mod projects;
mod questions;
mod queue;
mod server;
mod sessions;
mod settings;
mod usage;

use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bc_proto::{UnixListener, UnixStream};

pub use config::Config;
pub use core::Core;

/// Without clients, sessions or agents at work for this long, the core ends.
const IDLE_EXIT: Duration = Duration::from_secs(60);

/// Runs the core until it is told to stop, or it has nothing to do. Returns at
/// once if another one is running.
pub fn run() -> Result<()> {
    env::forget_who_started_us();
    let config = Config::from_env()?;
    std::fs::create_dir_all(&config.home).with_context(|| format!("creating {}", config.home.display()))?;
    // Held until the process ends, however it ends.
    let lock = File::create(config.home.join("core.lock")).context("creating core.lock")?;
    if !acquire(&lock, &config.home.join("core.sock"))? {
        return Ok(());
    }
    log::to_file(&config.home.join("core.log"));
    log!("core {} started, pid {}", env!("CARGO_PKG_VERSION"), std::process::id());
    let mut guardian = std::process::Command::new(&config.bc);
    if let Err(e) = bc_agents::start_guardian(guardian.args(["core", "guard"])) {
        log!("{e:#}");
    }
    let result = serve(config, IDLE_EXIT);
    match &result {
        Ok(()) => log!("core stopped"),
        Err(e) => log!("core failed: {e:#}"),
    }
    result
}

/// Waits for a core that is ending. False if there is one at work.
fn acquire(lock: &File, socket: &Path) -> Result<bool> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::Error(e)) => return Err(e).context("locking core.lock"),
            // It removes its socket first, and then its sessions take a while.
            Err(TryLockError::WouldBlock) if UnixStream::connect(socket).is_ok() => return Ok(false),
            Err(TryLockError::WouldBlock) => {
                anyhow::ensure!(Instant::now() < end, "another core is running but does not answer");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// The core without the parts that need a process of its own.
pub fn serve(config: Config, idle_exit: Duration) -> Result<()> {
    env::prepare_process();
    let core = Core::open(config)?;
    // It has the plugin that the sessions need, also those that come back now.
    core.follow_memory_settings();
    let path = core.config.home.join("core.sock");
    // Left by a core that did not end well; the lock says nobody uses it.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| {
        format!("listening on {} (Unix sockets need a path shorter than 104 bytes)", path.display())
    })?;
    // Clients that connect meanwhile wait, instead of seeing half of it.
    core.restore();
    core.resume_flows();
    core.resume_plans();
    server::accept(Arc::clone(&core), listener)?;
    core.wait_until_done(idle_exit);
    let _ = std::fs::remove_file(&path);
    core.close();
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn only_one_core_at_a_time() {
        let dir = tempfile::Builder::new().prefix("bc").tempdir_in("/tmp").unwrap();
        let socket = dir.path().join("core.sock");
        let open = || File::create(dir.path().join("core.lock")).unwrap();
        let first = open();
        assert!(acquire(&first, &socket).unwrap());
        // It answers: the second one has nothing to do.
        let listener = UnixListener::bind(&socket).unwrap();
        assert!(!acquire(&open(), &socket).unwrap());
        // It is ending: the second one takes its place.
        drop(listener);
        std::fs::remove_file(&socket).unwrap();
        let ending = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(first);
        });
        assert!(acquire(&open(), &socket).unwrap());
        ending.join().unwrap();
    }
}
