//! The background process that owns sessions and data. Clients talk to it
//! through a socket; it is the only one that opens the database.

mod agents;
mod awake;
mod changes;
mod claude;
mod config;
mod core;
mod env;
mod flow;
mod git;
mod home;
mod live;
mod log;
mod memory;
mod messages;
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
mod telegram;
mod usage;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use bc_proto::UnixListener;

pub use claude::{ALLOWED as ALLOWED_COMMANDS, SKILLS as DELIVERED_SKILLS};
pub use config::Config;
pub use core::Core;

/// Without clients, sessions or agents at work for this long, the core ends.
const IDLE_EXIT: Duration = Duration::from_secs(60);

/// Runs the core until it is told to stop, or it has nothing to do. Returns at
/// once if another one is running.
pub fn run() -> Result<()> {
    env::forget_who_started_us();
    let mut config = Config::from_env()?;
    let user = std::env::home_dir().context("no home directory")?;
    let fixed = std::env::var_os("BC_HOME").filter(|d| !d.is_empty()).map(PathBuf::from);
    // Held until the process ends, however it ends.
    let Some(claim) = home::claim(&user, fixed.as_deref())? else {
        return Ok(());
    };
    config.home = claim.home;
    log::to_file(&config.home.join("core.log"));
    if let Some(note) = &claim.note {
        log!("{note}");
    }
    log!("core {} started, pid {}", env!("CARGO_PKG_VERSION"), std::process::id());
    let mut guardian = std::process::Command::new(&config.bc);
    if let Err(e) = bc_agents::start_guardian(guardian.args(["core", "guard"])) {
        log!("{e:#}");
    }
    let result = serve(config, IDLE_EXIT);
    drop(claim.lock);
    match &result {
        Ok(()) => log!("core stopped"),
        Err(e) => log!("core failed: {e:#}"),
    }
    result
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
    awake::spawn(&core);
    core.start_telegram();
    server::accept(Arc::clone(&core), listener)?;
    core.wait_until_done(idle_exit);
    let _ = std::fs::remove_file(&path);
    // Before the terminals are killed: the bot must not say what they did.
    core.stop_telegram();
    core.close();
    Ok(())
}
