//! A core for each test, and its clients.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bc_core::Config;
use bc_proto::*;
use serde_json::{Value, json};
use tempfile::TempDir;

pub const WAIT: Duration = Duration::from_secs(10);

/// Writes its arguments to `args`, one run per line, and what it reads to
/// `input`. Its `BC_RUN` goes to `runs`. Without a terminal, it is the script
/// `bin/headless`.
const CLAUDE: &str = r#"#!/bin/sh
if [ "$1" = -p ]; then
  # A question to a model does not know where the core is.
  export BC_HOME="${BC_HOME-${0%/bin/claude}}"
  if [ -n "$BC_AGENT_ID" ]; then
    previous=
    for arg; do
      if [ "$previous" = --settings ]; then
        printf '%s\n' "$arg" > "$BC_HOME/settings-$BC_AGENT_ID"
        break
      fi
      previous=$arg
    done
  fi
  exec sh "$BC_HOME/bin/headless" "$@"
fi
echo "$BC_RUN" >> "$BC_HOME/runs"
echo "$@" >> "$BC_HOME/args"
printf '\033[?2004hready\n'
exec tee "$BC_HOME/input"
"#;

/// Functions for the scripts of agents.
const AGENT: &str = r#"
line() { printf '{"type":"assistant","message":{"content":[%s]}}\n' "$1"; }
say() { line '{"type":"text","text":"'"$1"'"}'; }
tool() { line '{"type":"tool_use","id":"t","name":"Bash","input":{"command":"'"$1"'"}}'; }
answer() { printf '{"type":"result","result":"%s"}\n' "$1"; }
wait_for() { until [ -e "$BC_HOME/$1" ]; do [ -d "$BC_HOME" ] || exit; sleep 0.02; done; }
"#;

/// Where Telegram is, for a test that does not ask for a fake: nothing listens there.
const NO_TELEGRAM: &str = "http://127.0.0.1:9";

pub struct Core {
    pub dir: TempDir,
    /// Of agents, from the next start.
    pub idle_timeout: Duration,
    pub clear_timeout: Duration,
    /// Of Telegram, from the next start.
    pub telegram_api: String,
    thread: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Core {
    pub fn new() -> Self {
        Self::with_telegram(NO_TELEGRAM)
    }

    /// A core whose bot talks to `telegram_api`, such as a [`crate::fake::Fake`].
    pub fn with_telegram(telegram_api: &str) -> Self {
        // In /tmp because socket paths must be short.
        let dir = tempfile::Builder::new().prefix("bc").tempdir_in("/tmp").unwrap();
        for sub in ["api/src", "web", "claude/projects/x", "bin"] {
            std::fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        // No test talks to GitHub, not even by mistake.
        // Records each start in `awake`. It is killed when it ends, so a test
        // checks that the process is gone instead of an end line.
        let caffeinate = format!(
            "#!/bin/sh\necho \"$$ $*\" >> '{}'\nexec sleep 1000\n",
            dir.path().join("awake").display()
        );
        for (name, script) in [("claude", CLAUDE), ("gh", "#!/bin/sh\nexit 1\n"), ("caffeinate", &caffeinate)]
        {
            let path = dir.path().join("bin").join(name);
            std::fs::write(&path, script).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut core = Self {
            dir,
            idle_timeout: Duration::from_secs(60),
            clear_timeout: WAIT * 2,
            telegram_api: telegram_api.into(),
            thread: None,
        };
        core.start(Duration::from_secs(3600));
        core
    }

    pub fn start(&mut self, idle_exit: Duration) {
        let config = Config {
            home: self.path(""),
            claude: vec![self.path("bin/claude").display().to_string()],
            claude_dir: self.path("claude"),
            shell: "/bin/sh".into(),
            bc: self.path("bin/bcode"),
            env: Some(vec![
                ("FROM_SHELL".into(), "sí".into()),
                ("PATH".into(), self.search_path()),
                // A login shell writes its history there.
                ("HOME".into(), self.path("").display().to_string()),
            ]),
            silent_start: Duration::from_millis(1000),
            idle_timeout: Some(self.idle_timeout),
            settle: Duration::ZERO,
            clear_timeout: self.clear_timeout,
            caffeinate: Some(self.path("bin/caffeinate")),
            telegram_api: self.telegram_api.clone(),
        };
        self.thread = Some(thread::spawn(move || bc_core::serve(config, idle_exit)));
    }

    fn search_path(&self) -> String {
        format!("{}:{}", self.path("bin").display(), std::env::var("PATH").unwrap())
    }

    /// As when the user quits everything, or updates.
    pub fn stop(&mut self) {
        assert!(matches!(self.connect().ask(Request::Shutdown { force: true }), Reply::Ok));
        self.join();
    }

    pub fn join(&mut self) {
        self.thread.take().unwrap().join().unwrap().unwrap();
    }

    /// Whether the core has ended by itself, without a request to stop.
    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Waits for the core to end by itself, and takes its result.
    pub fn wait_finished(&mut self) {
        let end = Instant::now() + WAIT;
        while !self.finished() {
            assert!(Instant::now() < end, "the core did not end");
            thread::sleep(Duration::from_millis(10));
        }
        self.join();
    }

    pub fn path(&self, sub: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(sub)
    }

    pub fn connect(&self) -> Client {
        let end = Instant::now() + WAIT;
        loop {
            match UnixStream::connect(self.path("core.sock")) {
                Ok(mut stream) => {
                    stream.set_read_timeout(Some(WAIT)).unwrap();
                    send(&mut stream, &Hello::new()).unwrap();
                    let hello: Hello = receive(&mut stream).unwrap().unwrap();
                    assert_eq!(hello.protocol, PROTOCOL);
                    return Client(stream);
                }
                Err(e) => assert!(Instant::now() < end, "{e}"),
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn project(&self) -> Project {
        let folder = |name| NewFolder { path: self.path(name), alias: None };
        self.connect().project(Request::CreateProject {
            name: "tienda".into(),
            folders: vec![folder("api"), folder("web")],
        })
    }

    pub fn restart(&mut self) {
        self.stop();
        self.start(Duration::from_secs(3600));
    }

    /// Like [`Self::restart`], but the core ends by itself after `idle_exit`
    /// without clients.
    pub fn restart_idle(&mut self, idle_exit: Duration) {
        self.stop();
        self.start(idle_exit);
    }

    /// Writes the script of an agent, and returns the backend that runs it.
    pub fn script(&self, name: &str, script: &str) -> Value {
        let path = self.path("bin").join(name);
        std::fs::write(&path, format!("{AGENT}{script}\n")).unwrap();
        json!({"command": "/bin/sh", "args": [path]})
    }

    /// Creates a file that an agent waits for.
    pub fn touch(&self, name: &str) {
        std::fs::write(self.path(name), "").unwrap();
    }

    /// A file that an agent writes, once it has a whole line.
    pub fn read(&self, name: &str) -> String {
        let end = Instant::now() + WAIT;
        loop {
            let text = std::fs::read_to_string(self.path(name)).unwrap_or_default();
            if text.ends_with('\n') {
                return text.trim().to_owned();
            }
            assert!(Instant::now() < end, "no {name}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn claude_runs(&self) -> Vec<String> {
        let args = std::fs::read_to_string(self.path("args")).unwrap_or_default();
        args.lines().map(str::to_owned).collect()
    }

    pub fn agent_settings(&self, id: &str) -> Value {
        serde_json::from_str(&self.read(&format!("settings-{id}"))).unwrap()
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if self.thread.is_none() {
            return;
        }
        if !thread::panicking() {
            return self.stop();
        }
        // Its agents would go on without the test.
        if let Ok(mut stream) = UnixStream::connect(self.path("core.sock")) {
            let _ = send(&mut stream, &Hello::new());
            let _ = receive::<Hello>(&mut stream);
            let _ = send(&mut stream, &Request::Shutdown { force: true });
            let _ = receive::<Reply>(&mut stream);
        }
    }
}

pub struct Client(pub UnixStream);

impl Client {
    pub fn ask(&mut self, request: Request) -> Reply {
        send(&mut self.0, &request).unwrap();
        receive(&mut self.0).unwrap().expect("a reply")
    }

    #[track_caller]
    pub fn ok(&mut self, request: Request) {
        let reply = self.ask(request);
        assert!(matches!(reply, Reply::Ok), "{reply:?}");
    }

    #[track_caller]
    pub fn error(&mut self, request: Request) -> String {
        match self.ask(request) {
            Reply::Error(e) => e,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    pub fn project(&mut self, request: Request) -> Project {
        match self.ask(request) {
            Reply::Project(p) => p,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    pub fn session(&mut self, request: Request) -> Session {
        match self.ask(request) {
            Reply::Session(s) => *s,
            other => panic!("{other:?}"),
        }
    }

    pub fn start(&mut self, place: Place, kind: SessionKind, args: &[&str]) -> Session {
        let args = args.iter().map(|s| s.to_string()).collect();
        self.session(Request::StartSession(StartSession {
            place,
            kind,
            name: None,
            args,
            size: Size::default(),
            beside: None,
        }))
    }

    pub fn snapshot(&mut self) -> Snapshot {
        match self.ask(Request::Snapshot) {
            Reply::Snapshot(s) => s,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    pub fn agent(&mut self, request: Request) -> Agent {
        match self.ask(request) {
            Reply::Agent(a) => *a,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    pub fn question(&mut self, request: Request) -> Question {
        match self.ask(request) {
            Reply::Question(q) => q,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    pub fn wait(&mut self, what: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let end = Instant::now() + WAIT;
        loop {
            let snapshot = self.snapshot();
            if what(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < end, "{snapshot:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    pub fn wait_agent(&mut self, id: &str, what: impl Fn(&Agent) -> bool) -> Agent {
        self.wait(|s| s.agent(id).is_some_and(&what)).agent(id).cloned().unwrap()
    }

    #[track_caller]
    pub fn wait_session(&mut self, id: &str, what: impl Fn(&Session) -> bool) -> Session {
        let end = Instant::now() + WAIT;
        loop {
            let session = self.snapshot().session(id).cloned().expect("the session");
            if what(&session) {
                return session;
            }
            assert!(Instant::now() < end, "{session:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[track_caller]
    pub fn wait_text(&mut self, id: &str, what: &str) -> String {
        let end = Instant::now() + WAIT;
        loop {
            let reply = self.ask(Request::ReadScreen { session: id.into(), history: 100 });
            let Reply::Text(text) = reply else { panic!("{reply:?}") };
            if text.contains(what) {
                return text;
            }
            assert!(Instant::now() < end, "no {what:?} in {text:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn hook(&mut self, session: &str, event: &str, payload: Value) {
        let reply =
            self.ask(Request::Hook { session: session.into(), run: None, event: event.into(), payload });
        assert!(matches!(reply, Reply::Hook(_)), "{reply:?}");
    }

    pub fn attach(mut self, session: &str, cols: u16, rows: u16) -> Attached {
        self.ok(Request::Attach { session: session.into(), size: Size { cols, rows, ..Size::default() } });
        Attached { stream: self.0, seen: String::new(), size: None }
    }
}

pub struct Attached {
    pub stream: UnixStream,
    pub seen: String,
    pub size: Option<(u16, u16)>,
}

impl Attached {
    pub fn frame(&mut self) -> Option<Frame> {
        let frame = Frame::read(&mut self.stream).unwrap();
        match &frame {
            Some(Frame::Screen(bytes)) => self.seen = String::from_utf8_lossy(bytes).into(),
            Some(Frame::Output(bytes)) => self.seen += &String::from_utf8_lossy(bytes),
            Some(Frame::Size(s)) => self.size = Some((s.cols, s.rows)),
            _ => {}
        }
        frame
    }

    pub fn until(&mut self, what: &str) {
        while !self.seen.contains(what) {
            assert!(self.frame().is_some(), "ended without {what:?}: {:?}", self.seen);
        }
    }

    pub fn write(&mut self, text: &str) {
        Frame::Input(text.into()).write(&mut self.stream).unwrap();
    }
}
