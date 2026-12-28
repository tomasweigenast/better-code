use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::{
    Agent, AgentStatus, AgentUpdate, Change, Entry, Event, Hello, Reply, Request, StallReason, UnixStream,
    What, now, send,
};
use serde_json::{Value, json};

use crate::fake::{
    Core, agent, bc, end, home, run_with_input, run_with_open_pipe, run_without_reader, stderr, stdout,
};

const GO_ON: &str = "Agent a1b2 is still working. Go on waiting with: bcode agents wait a1b2\n";
const STARTED: &str = "agent a1b2 started: review with claude/opus\n";
/// Longer than any test.
const FOREVER: Duration = Duration::from_secs(60);

fn tool(at: i64, summary: &str) -> Entry {
    let what = What::Tool { id: "1".into(), name: "Bash".into(), summary: summary.into(), input: "".into() };
    Entry { at, what }
}

fn text(text: &str) -> Entry {
    Entry { at: 1, what: What::Text { text: text.into() } }
}

fn entries(stream: &mut UnixStream, entries: Vec<Entry>) {
    let _ = send(stream, &AgentUpdate::Entries(entries));
}

/// A core whose agents do what `work` says.
fn working(work: impl Fn(&mut UnixStream) + Send + Sync + 'static) -> Core {
    let on_stream = move |request: &Request, mut stream: UnixStream| {
        if let Request::WatchAgent { .. } = request {
            work(&mut stream);
        }
    };
    Core::with(Hello::new(), |_| None, on_stream)
}

fn with_status(status: AgentStatus) -> Agent {
    Agent { status, ..agent("a1b2") }
}

#[test]
fn delegates_and_prints_only_the_answer() {
    let core = working(|stream| {
        entries(stream, vec![text("I will look"), tool(1, "git diff"), tool(1, "cargo\ttest")]);
        end(stream, with_status(AgentStatus::Done), Some("No findings.\n"));
    });
    let dir = home();
    let args = ["delegate", "review", "--brief", "- Check it", "--path", "a.rs", "--path", "b.rs"];
    let choice = ["--backend", "codex", "--model", "m", "--effort", "high", "--project", "shop"];
    let output = bc(core.home.path(), &[&args[..], &choice].concat())
        .current_dir(dir.path())
        .env("BC_SESSION", "k3f9")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(stdout(&output), "No findings.\n");
    assert_eq!(stderr(&output), format!("{STARTED}→ Bash: git diff\n→ Bash: cargo test\n"));
    let directory = dir.path().canonicalize().unwrap();
    let expected = json!({
        "op": "start_agent", "role": "review", "brief": "- Check it", "files": ["a.rs", "b.rs"],
        "origin": {"session": "k3f9", "agent": null, "directory": directory, "project": "shop"},
        "choice": {"backend": "codex", "model": "m", "effort": "high"}, "notify": false,
    });
    assert_eq!(core.requests()[0], expected);
}

#[test]
fn reads_the_brief_from_a_file_or_the_input() {
    let core = Core::new();
    let file = core.home.path().join("brief.md");
    fs::write(&file, "from a file").unwrap();
    core.ok(&["delegate", "explore", "-f", file.to_str().unwrap(), "--detach"]);
    for args in [&["delegate", "explore", "-d"][..], &["delegate", "explore", "-d", "-f", "-"]] {
        let output = run_with_input(bc(core.home.path(), args), b"from the input");
        assert_eq!(stdout(&output), "a1b2\n", "{}", stderr(&output));
    }
    let briefs: Vec<_> = core.requests().into_iter().map(|r| r["brief"].clone()).collect();
    assert_eq!(briefs, ["from a file", "from the input", "from the input"]);
    assert!(core.requests().iter().all(|r| r["notify"] == true));
}

#[test]
fn an_input_that_never_ends_does_not_block() {
    let core = Core::new();
    let output = run_with_open_pipe(bc(core.home.path(), &["delegate", "review", "--brief", "x"]));
    assert_eq!(stdout(&output), "All good.\n");
    let output = run_with_open_pipe(bc(core.home.path(), &["delegate", "review"]));
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("the brief is empty"));
}

#[test]
fn wrong_work_is_not_started() {
    let core = Core::new();
    assert!(core.error(&["delegate", "review"]).contains("the brief is empty"));
    assert!(core.error(&["delegate", "review", "--brief", " "]).contains("the brief is empty"));
    assert!(core.error(&["delegate", "review", "-f", "/none/nope"]).starts_with("can't read /none/nope"));
    let output = run_with_input(bc(core.home.path(), &["delegate", "review"]), b"\xff\xfe");
    assert!(stderr(&output).contains("not UTF-8"));
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let args = ["delegate", "read", "--brief", "x", "--path"].map(std::ffi::OsStr::new);
        let path = std::ffi::OsStr::from_bytes(b"a\xff");
        let output = bc(core.home.path(), &[&args[..], &[path]].concat()).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains("is not UTF-8; rename it"), "{}", stderr(&output));
    }
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn an_agent_can_not_delegate() {
    // Before anything else: there is not even a core.
    let home = home();
    let mut command = bc(home.path(), &["delegate", "review"]);
    command.env("BC_AGENT_ID", "a1b2");
    let output = run_with_open_pipe(command);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("bcode: an agent can't delegate"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn says_how_the_work_ended() {
    let run = |status: AgentStatus, answer: Option<&'static str>| {
        let core = working(move |stream| end(stream, with_status(status.clone()), answer));
        let output = core.bc(&["agents", "wait", "a1b2"]);
        (output.status.code().unwrap(), stdout(&output).to_owned(), stderr(&output))
    };
    let (code, out, err) = run(AgentStatus::Failed { error: "no credit".into() }, Some("Half of it"));
    assert_eq!((code, &*out), (1, "Half of it\n"));
    assert_eq!(err, "bcode: agent a1b2 failed: no credit; see what it did with `bcode agents log a1b2`\n");
    let (code, out, err) = run(AgentStatus::Done, None);
    assert_eq!((code, &*out, &*err), (0, "", "agent a1b2 ended without an answer\n"));
    let (code, _, err) = run(AgentStatus::Stopped, None);
    assert!(code == 1 && err.contains("the user stopped agent a1b2"), "{err}");
    let (code, _, err) = run(AgentStatus::Interrupted, None);
    assert!(code == 1 && err.contains("the core stopped"), "{err}");
}

#[test]
fn says_why_the_work_can_not_start() {
    let core = Core::answering(|request| match request {
        Request::StartAgent(_) => Some(Reply::Error("unknown role \"x\"".into())),
        Request::WatchAgent { .. } => Some(Reply::Error("there is no agent zz".into())),
        _ => None,
    });
    assert_eq!(core.error(&["delegate", "x", "--brief", "x"]), "unknown role \"x\"");
    assert_eq!(core.error(&["agents", "wait", "zz"]), "there is no agent zz; see `bcode agents ls --all`");
    assert_eq!(core.error(&["agents", "log", "zz"]), "there is no agent zz; see `bcode agents ls --all`");
}

#[test]
fn the_agent_goes_on_when_the_time_is_over() {
    let core = working(|_| thread::sleep(FOREVER));
    let started = Instant::now();
    let output = core.bc(&["delegate", "review", "--brief", "x", "--timeout", "1s"]);
    assert!((Duration::from_secs(1)..Duration::from_secs(4)).contains(&started.elapsed()));
    assert_eq!((output.status.code(), stdout(&output)), (Some(3), GO_ON));
    assert!(core.requests().iter().all(|r| r["op"] != "stop_agent"));
}

#[test]
fn a_session_that_stops_waiting_is_told_when_it_ends() {
    let core = Core::with(Hello::new(), |_| None, |_, _| thread::sleep(FOREVER));
    let args = ["delegate", "review", "--brief", "x", "--timeout", "1s"];
    let output = bc(core.home.path(), &args).env("BC_SESSION", "k3f9").output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    let said = stdout(&output);
    assert!(said.starts_with("Agent a1b2 is still working. Don't wait for it"), "{said}");
    let left = core.requests().into_iter().find(|r| r["op"] == "notify_end").unwrap();
    assert_eq!((&left["agent"], &left["origin"]["session"]), (&json!("a1b2"), &json!("k3f9")));
}

#[test]
fn a_session_that_got_the_answer_takes_the_news() {
    let core = Core::new();
    let args = ["agents", "wait", "a1b2"];
    let output = bc(core.home.path(), &args).env("BC_SESSION", "k3f9").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let taken = core.requests().into_iter().find(|r| r["op"] == "messages").unwrap();
    assert_eq!((&taken["agent"], &taken["unread"]), (&json!("a1b2"), &json!(true)));
}

/// Runs it and returns when it printed its first progress.
fn started(core: &Core, args: &[&str]) -> (Child, BufReader<impl Read + use<>>) {
    let mut child = bc(core.home.path(), args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut progress = BufReader::new(child.stderr.take().unwrap());
    progress.read_line(&mut String::new()).unwrap();
    (child, progress)
}

#[test]
fn the_agent_goes_on_when_the_command_is_interrupted() {
    let core = working(|stream| {
        entries(stream, vec![tool(1, "x")]);
        thread::sleep(FOREVER);
    });
    for signal in [libc::SIGINT, libc::SIGTERM] {
        let (child, mut progress) = started(&core, &["delegate", "review", "--brief", "x"]);
        // The tool: from here on it is waiting.
        progress.read_line(&mut String::new()).unwrap();
        // SAFETY: a process of this test that has not been waited for.
        unsafe { libc::kill(child.id() as i32, signal) };
        let output = child.wait_with_output().unwrap();
        assert_eq!((output.status.code(), stdout(&output)), (Some(3), GO_ON));
    }
}

#[test]
fn says_that_a_stalled_agent_needs_the_user() {
    let stalled =
        || with_status(AgentStatus::Stalled { reason: StallReason::Silent, detail: "no output".into() });
    let on_stream = move |request: &Request, mut stream: UnixStream| match request {
        Request::Subscribe => {
            let changes = [Change::Agent(agent("zzzz").into()), Change::Agent(stalled().into())];
            for (i, change) in changes.into_iter().enumerate() {
                let _ = send(&mut stream, &Event { seq: i as u64 + 2, change });
            }
            thread::sleep(Duration::from_millis(500));
            let running = Agent { backend: "codex".into(), model: None, ..agent("a1b2") };
            let _ = send(&mut stream, &Event { seq: 4, change: Change::Agent(running.into()) });
            thread::sleep(FOREVER);
        }
        _ => {
            thread::sleep(Duration::from_millis(1500));
            end(&mut stream, with_status(AgentStatus::Done), Some("Done"));
        }
    };
    let core = Core::with(Hello::new(), |_| None, on_stream);
    let output = core.bc(&["delegate", "review", "--brief", "x"]);
    let expected = "agent a1b2 is stalled: no output. The user must decide: \
        `bcode agents switch a1b2 --backend <name>` or `bcode agents stop a1b2`\nagent a1b2 goes on with codex\n";
    assert_eq!(stderr(&output), format!("{STARTED}{expected}"));
    assert_eq!(stdout(&output), "Done\n");
}

#[test]
fn does_not_repeat_the_progress_after_a_reconnection() {
    let times = AtomicUsize::new(0);
    let core = working(move |stream| {
        entries(stream, vec![tool(1, "one")]);
        entries(stream, vec![tool(1, "two")]);
        // The first connection ends here.
        if times.fetch_add(1, Ordering::Relaxed) > 0 {
            entries(stream, vec![tool(1, "three")]);
            end(stream, with_status(AgentStatus::Done), Some("Done"));
        }
    });
    let output = core.bc(&["delegate", "review", "--brief", "x"]);
    assert_eq!(stdout(&output), "Done\n");
    let lost = "lost the connection to the core; waiting for it to be back\n";
    let expected = format!("{STARTED}→ Bash: one\n→ Bash: two\n{lost}→ Bash: three\n");
    assert_eq!(stderr(&output), expected);
}

#[test]
fn waiting_shows_only_what_is_new() {
    let core = working(|stream| {
        entries(stream, vec![tool(1, "old")]);
        entries(stream, vec![tool(now(), "new")]);
        end(stream, with_status(AgentStatus::Done), Some("Done"));
    });
    let output = core.bc(&["agents", "wait", "a1"]);
    assert_eq!((stdout(&output), &*stderr(&output)), ("Done\n", "→ Bash: new\n"));
    assert_eq!(core.requests(), [json!({"op": "watch_agent", "agent": "a1b2"})]);
}

#[test]
fn lists_agents() {
    let core = Core::new();
    let expected = "\
ID    STATE    ROLE    BACKEND      PROJECT  TITLE            AGE  DOING
a1b2  working  review  claude/opus  Shop     Check the login  3m   Bash: cargo test
";
    assert_eq!(core.ok(&["agents", "ls"]), expected);
    let all = core.ok(&["agents", "ls", "--all"]);
    assert!(all.contains("c3d4  failed   review  codex ") && all.contains("no credit"), "{all}");
    let json: Value = serde_json::from_str(&core.ok(&["agents", "ls", "--json"])).unwrap();
    assert_eq!((json.as_array().unwrap().len(), &json[0]["id"]), (1, &json!("a1b2")));
    let quiet = Core::answering(|request| match request {
        Request::Snapshot => Some(Reply::Snapshot(Default::default())),
        _ => None,
    });
    assert_eq!(quiet.ok(&["agents", "ls"]), "no working agents\n");
    assert_eq!(quiet.ok(&["agents", "ls", "-a"]), "no agents\n");
}

#[test]
fn prints_what_an_agent_did() {
    let past = || {
        let result = What::ToolResult { id: "1".into(), output: "long".into(), error: false };
        vec![text("I look\x1b[2J"), tool(1, "ls"), Entry { at: 1, what: result }]
    };
    // It works and says nothing more: only what it did until now.
    let core = working(move |stream| {
        entries(stream, past());
        thread::sleep(FOREVER);
    });
    assert_eq!(core.ok(&["agents", "log", "a1b2"]), "I look[2J\n  → Bash: ls\n");
    // To the end.
    let core = working(move |stream| {
        entries(stream, past());
        thread::sleep(Duration::from_millis(800));
        entries(stream, vec![text("Bye")]);
        end(stream, with_status(AgentStatus::Done), Some("Bye"));
    });
    assert_eq!(core.ok(&["agents", "log", "a1b2", "--follow"]), "I look[2J\n  → Bash: ls\nBye\n");
    // Its work is over: all of it, however long it takes to come.
    let over = |request: &Request| match request {
        Request::WatchAgent { .. } => Some(Reply::Agent(with_status(AgentStatus::Done).into())),
        _ => None,
    };
    let slow = |request: &Request, mut stream: UnixStream| {
        if let Request::WatchAgent { .. } = request {
            thread::sleep(Duration::from_millis(800));
            entries(&mut stream, vec![text("Bye")]);
            end(&mut stream, with_status(AgentStatus::Done), None);
        }
    };
    assert_eq!(Core::with(Hello::new(), over, slow).ok(&["agents", "log", "a1b2"]), "Bye\n");
}

#[test]
fn a_reader_that_left_ends_the_log() {
    let core = working(|stream| {
        while send(stream, &AgentUpdate::Entries(vec![text("more")])).is_ok() {
            thread::sleep(Duration::from_millis(5));
        }
    });
    let output = run_without_reader(bc(core.home.path(), &["agents", "log", "a1b2", "--follow"]));
    assert!(output.status.success());
    assert_eq!(stderr(&output), "");
    let core = Core::new();
    let output = run_without_reader(bc(core.home.path(), &["delegate", "review", "--brief", "x"]));
    assert!(output.status.success(), "{}", stderr(&output));
}

#[test]
fn controls_agents() {
    let core = Core::new();
    core.ok(&["agents", "stop", "a1"]);
    core.ok(&["agents", "switch", "a1b2", "--backend", "codex", "--effort", "high"]);
    core.ok(&["agents", "switch", "c3d4", "--model", "m2"]);
    core.ok(&["agents", "rm", "c"]);
    let switch = |agent, backend, model: Value, effort: Value| {
        let choice = json!({"backend": backend, "model": model, "effort": effort});
        json!({"op": "switch_agent", "agent": agent, "choice": choice})
    };
    let expected = [
        json!({"op": "stop_agent", "agent": "a1b2"}),
        switch("a1b2", "codex", Value::Null, json!("high")),
        switch("c3d4", "codex", json!("m2"), Value::Null),
        json!({"op": "remove_agent", "agent": "c3d4"}),
    ];
    assert_eq!(core.requests(), expected);
}

#[test]
fn stopping_the_core_mentions_the_agents() {
    let core = Core::answering(|request| match request {
        Request::Shutdown { force: false } => Some(Reply::Error("1 agent is working".into())),
        _ => None,
    });
    assert_eq!(
        core.error(&["core", "stop"]),
        "1 agent is working; end them first, or stop it even so with --force"
    );
    assert!(core.ok(&["core", "status"]).ends_with("agents    1 working\n"));
}
