use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use bc_agents::{Answer, Cancel, Event, Prompts, Registry, Request, Role, RunError, run};
use bc_proto::{Usage, What};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A directory with fake agents.
pub struct Fake {
    pub dir: TempDir,
    pub request: Request,
    backends: Value,
    claude: Vec<String>,
}

pub struct Done {
    pub result: Result<Answer, RunError>,
    pub entries: Vec<What>,
    /// The processes that ran, with their backends.
    pub started: Vec<(u32, String)>,
    /// What the backends said they used, with the model.
    pub usage: Vec<(Usage, Option<String>)>,
}

impl Fake {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut request = Request::new(Role::default(), "BRIEF", dir.path());
        request.env = std::env::vars().filter(|(name, _)| name == "PATH").collect();
        request.kill_grace = Duration::from_millis(300);
        Self { dir, request, backends: json!({}), claude: vec!["/not/there".into()] }
    }

    /// Uses `script` instead of `claude`.
    pub fn claude(script: &str) -> Self {
        let mut fake = Self::new();
        fake.claude = vec![fake.script("claude", script)];
        fake
    }

    /// Uses `script` as the only backend, that prints its answer.
    pub fn text(script: &str) -> Self {
        Self::new().backend("x", script, json!({}))
    }

    pub fn script(&self, name: &str, script: &str) -> String {
        let path = self.dir.path().join(name);
        // By another process: if this one had the file open to write while
        // another test forks, it could not be executed.
        let source = self.dir.path().join(format!("{name}.source"));
        fs::write(&source, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Command::new("cp").arg("-p").args([&source, &path]).status().unwrap().success());
        path.to_str().unwrap().into()
    }

    /// Adds a backend. The first one is used by default.
    pub fn backend(mut self, name: &str, script: &str, mut spec: Value) -> Self {
        // By its name, better-code knows how some of them report.
        let command = spec.get("command").and_then(Value::as_str).unwrap_or(name).to_owned();
        spec["command"] = self.script(&command, script).into();
        self.backends[name] = spec;
        self.request.backend.get_or_insert(name.into());
        self
    }

    pub fn run(&self) -> Done {
        self.run_with(&Cancel::new(), |_| {})
    }

    pub fn run_with(&self, cancel: &Cancel, mut on_event: impl FnMut(&Event)) -> Done {
        let registry = Registry::new(serde_json::from_value(self.backends.clone()).unwrap()).unwrap();
        let registry = registry.with_claude(self.claude.clone());
        let (mut entries, mut started, mut usage) = (vec![], vec![], vec![]);
        let result = run(&registry, &Prompts::default(), &self.request, cancel, |event| {
            on_event(&event);
            match event {
                Event::Started { pid, backend, .. } => started.push((pid, backend)),
                Event::Entry(entry) => entries.push(entry.what),
                Event::Usage { usage: spent, model } => usage.push((spent, model)),
                Event::Background(_) | Event::Ended => {}
            }
        });
        Done { result, entries, started, usage }
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap_or_default().trim().to_owned()
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

impl Done {
    pub fn text(&self) -> &str {
        &self.result.as_ref().unwrap().text
    }

    pub fn failure(&self) -> &str {
        match &self.result {
            Err(RunError::Failed(message)) => message,
            other => panic!("{other:?}"),
        }
    }

    /// Everything that was written, whatever its kind.
    pub fn transcript(&self) -> String {
        self.entries.iter().map(|what| format!("{what:?}\n")).collect()
    }
}

/// Whether a process that should be over is still there after a moment: the
/// system takes a while to forget those that were killed.
pub fn alive(pid: &str) -> bool {
    assert!(!pid.is_empty(), "no pid");
    let there = || Command::new("kill").args(["-0", pid]).output().unwrap().status.success();
    let until = Instant::now() + Duration::from_secs(2);
    while there() {
        if Instant::now() >= until {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}
