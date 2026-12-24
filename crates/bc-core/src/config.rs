use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

/// What the core takes from outside, so that tests can replace it.
pub struct Config {
    /// Holds the database, the socket and the log.
    pub home: PathBuf,
    /// The command that starts Claude Code.
    pub claude: Vec<String>,
    /// Where Claude Code keeps its conversations.
    pub claude_dir: PathBuf,
    /// The user's shell.
    pub shell: String,
    /// The `bcode` program, for hooks.
    pub bc: PathBuf,
    /// The environment of sessions. `None`: ask the user's login shell, since
    /// an app opened from Finder does not get the PATH of terminals.
    pub env: Option<Vec<(String, String)>>,
    /// How long Claude Code may take to start before we think that it waits
    /// for the user.
    pub silent_start: Duration,
    /// How long a headless agent may say nothing before it counts as hung.
    /// `None`: what the settings say (`agent_idle_minutes`).
    pub idle_timeout: Option<Duration>,
    /// What Claude Code needs between saying that it is ready and being it.
    pub settle: Duration,
    /// How long `/clear` may take. Then we go on as if it had worked.
    pub clear_timeout: Duration,
    /// The `caffeinate` program that keeps the Mac awake. `None`: never.
    pub caffeinate: Option<PathBuf>,
    /// Where the Telegram bot talks to. Tests use a fake.
    pub telegram_api: String,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let home = std::env::home_dir().context("no home directory")?;
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        Ok(Self {
            home: bc_proto::home(),
            claude: vec![var("BC_CLAUDE").unwrap_or_else(|| "claude".into())],
            claude_dir: var("CLAUDE_CONFIG_DIR").map_or_else(|| home.join(".claude"), PathBuf::from),
            shell: var("SHELL")
                .unwrap_or_else(|| if cfg!(windows) { "powershell.exe" } else { "/bin/sh" }.into()),
            // Through a symlink (the one in the PATH) the hooks must still point
            // inside the app, so that they keep working when the link changes.
            bc: std::env::current_exe().and_then(|exe| exe.canonicalize().or(Ok(exe)))?,
            env: None,
            silent_start: Duration::from_secs(8),
            idle_timeout: None,
            settle: Duration::from_secs(1),
            clear_timeout: Duration::from_secs(8),
            caffeinate: cfg!(target_os = "macos").then(|| PathBuf::from("/usr/bin/caffeinate")),
            telegram_api: telegram_api(var("BC_TELEGRAM_API")),
        })
    }
}

/// The address of Telegram. Another one is only for trying the app against a
/// fake, and only in debug builds, on this machine.
fn telegram_api(given: Option<String>) -> String {
    match given {
        Some(api) if cfg!(debug_assertions) && api.starts_with("http://127.0.0.1:") => api,
        _ => "https://api.telegram.org".into(),
    }
}
