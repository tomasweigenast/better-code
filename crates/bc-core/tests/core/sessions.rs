use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::{Value, json};

use crate::harness::{Client, Core, WAIT};

fn directory(path: PathBuf) -> Place {
    Place::Directory(path)
}

#[test]
fn a_shell_from_start_to_end() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let script = "stty size; read x; echo \"$x $BC_SESSION $FROM_SHELL ${PATH%%:*} $PWD\"; exit 7";
    let s = c.start(directory(core.path("api/src")), SessionKind::Shell, &["sh", "-c", script]);
    assert!(s.running());
    let mut terminal = core.connect().attach(&s.id, 200, 30);
    terminal.write("hola\r");
    let want = format!("hola {} sí {} {}", s.id, core.path("bin").display(), core.path("api/src").display());
    terminal.until(&want);
    while !matches!(terminal.frame(), Some(Frame::Exit(7))) {}
    assert_eq!(terminal.frame(), None);

    let ended = c.wait_session(&s.id, |s| !s.running());
    assert_eq!(ended.status, SessionStatus::Ended { code: 7 });
    assert!(ended.ended_at.is_some());
    // Its last screen is still there, for reading and for attaching.
    c.wait_text(&s.id, &want);
    let mut late = core.connect().attach(&s.id, 80, 24);
    late.until("hola");
    c.ok(Request::RemoveSession { session: s.id.clone() });
    assert_eq!(c.snapshot().sessions, []);
}

#[test]
fn the_session_survives_its_clients_and_follows_the_size_of_who_types() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let s = c.start(directory(core.path("api")), SessionKind::Shell, &["cat"]);
    let mut big = core.connect().attach(&s.id, 150, 50);
    big.write("uno\r");
    big.until("uno\r\nuno");
    let mut small = core.connect().attach(&s.id, 60, 20);
    small.until("uno");
    assert_eq!(small.size, Some((60, 20)));
    big.write("dos\r");
    small.until("dos\r\ndos");
    assert_eq!(small.size, Some((150, 50)));
    drop(big);
    drop(small);
    let mut back = core.connect().attach(&s.id, 80, 24);
    back.until("dos");
    back.write("tres\r");
    back.until("tres\r\ntres");
    assert!(c.snapshot().session(&s.id).unwrap().running());
}

#[test]
fn sessions_are_ended_even_if_they_refuse() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let script = "trap '' HUP; echo listo; while :; do sleep 0.1; done";
    let s = c.start(directory(core.path("web")), SessionKind::Shell, &["sh", "-c", script]);
    c.wait_text(&s.id, "listo");
    let project = s.project;
    let error = c.error(Request::DeleteProject { project });
    assert!(error.contains("1 running session"), "{error}");
    assert!(c.error(Request::RemoveSession { session: s.id.clone() }).contains("is running"));
    assert!(
        c.error(Request::Resume { session: s.id.clone(), size: Size::default() }).contains("already running")
    );
    c.ok(Request::Kill { session: s.id.clone() });
    let ended = c.wait_session(&s.id, |s| !s.running());
    assert_eq!(ended.status, SessionStatus::Ended { code: 0 }, "it did not fail");
    c.ok(Request::DeleteProject { project });
    let after = c.snapshot();
    assert_eq!((after.projects.len(), after.sessions.len()), (0, 0));
}

#[test]
fn claude_reports_what_it_does() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let s = c.start(Place::Folder(project.folders[1].id), SessionKind::Claude, &["--model", "opus"]);
    assert_eq!(s.cwd, core.path("web"));
    let id = s.id.as_str();
    c.wait_text(id, "ready");
    let args = core.claude_runs().join("");
    assert!(args.starts_with(&format!("--add-dir {} --settings", core.path("api").display())), "{args}");
    assert!(args.ends_with(&format!("--session-id {} --model opus", s.claude_id.unwrap())), "{args}");

    c.hook(id, "SessionStart", json!({"session_id": "otra"}));
    c.hook(id, "UserPromptSubmit", json!({}));
    c.ok(Request::StatusLine {
        session: id.into(),
        run: None,
        payload: json!({"model": {"display_name": "Opus"}}),
    });
    let now = c.snapshot().session(id).cloned().unwrap();
    assert_eq!((now.claude_id.as_deref(), now.live.state), (Some("otra"), Activity::Working));
    assert_eq!(now.live.model.as_deref(), Some("Opus"));

    // Two dialogs, whose hooks wait in their own connections.
    let answer = |permission, answer| Request::AnswerPermission { session: id.into(), permission, answer };
    let live = |c: &mut Client| c.snapshot().session(id).unwrap().live.clone();
    assert!(c.error(answer(0, PermissionAnswer::Allow)).contains("not asking"));
    let tool = |command: &str| json!({"tool_name": "Bash", "tool_input": {"command": command}});
    let mut ask = |command: &str| {
        let mut hook = core.connect();
        let request = Request::Hook {
            session: id.into(),
            run: None,
            event: "PermissionRequest".into(),
            payload: tool(command),
        };
        send(&mut hook.0, &request).unwrap();
        let what = |s: &Session| s.live.permission.as_ref().is_some_and(|p| p.summary == "ls");
        c.wait_session(id, what);
        thread::sleep(Duration::from_millis(50));
        let shown = c.snapshot().session(id).unwrap().live.permission.clone();
        (hook, shown.unwrap().id)
    };
    let (mut first, first_id) = ask("ls");
    let (mut second, _) = ask("rm x");
    let output = |hook: &mut Client| match receive(&mut hook.0).unwrap() {
        Some(Reply::Hook(output)) => output.stdout,
        other => panic!("{other:?}"),
    };
    assert!(c.snapshot().session(id).unwrap().needs_user());
    // Another tool, running at the same time, does not hide them.
    c.hook(id, "PostToolUse", tool("sleep 1"));
    assert_eq!(live(&mut c).state, Activity::Permission);
    assert!(c.error(answer(first_id, PermissionAnswer::AllowAlways)).contains("only be given once"));
    c.ok(answer(first_id, PermissionAnswer::Allow));
    assert_eq!(output(&mut first).unwrap()["hookSpecificOutput"]["decision"]["behavior"], "allow");
    let second_id = live(&mut c).permission.unwrap().id;
    assert_ne!(first_id, second_id);
    assert_eq!(live(&mut c).permission.unwrap().summary, "rm x");
    // A button of the dialog that is over does not answer this one.
    let error = c.error(answer(first_id, PermissionAnswer::Allow));
    assert!(error.contains("is over"), "{error}");
    assert_eq!(live(&mut c).permission.unwrap().id, second_id);
    // The second one is answered in the terminal: its hook has nothing to say.
    let mut terminal = core.connect().attach(id, 80, 24);
    terminal.write("1");
    assert_eq!(output(&mut second), None);
    assert_eq!(live(&mut c).state, Activity::Working);

    // It ended, and its last hooks come late.
    c.ok(Request::Kill { session: id.into() });
    c.wait_session(id, |s| !s.running());
    c.hook(id, "PermissionRequest", json!({"tool_name": "Bash"}));
    assert_eq!(c.snapshot().session(id).unwrap().live.state, Activity::Idle);
}

/// Opens a dialog with a hook that waits in its own connection. Returns the
/// connection, which must stay open, and the id of the dialog.
fn open_dialog(core: &Core, c: &mut Client, session: &str, command: &str) -> (Client, u64) {
    let mut hook = core.connect();
    let payload = json!({"tool_name": "Bash", "tool_input": {"command": command}});
    let request =
        Request::Hook { session: session.into(), run: None, event: "PermissionRequest".into(), payload };
    send(&mut hook.0, &request).unwrap();
    let shown = c.wait_session(session, |s| s.live.permission.as_ref().is_some_and(|p| p.summary == command));
    (hook, shown.live.permission.unwrap().id)
}

#[test]
fn permission_ids_are_never_reused_even_after_a_restart() {
    let mut core = Core::new();
    core.project();
    let mut c = core.connect();
    let id = c.start(directory(core.path("api")), SessionKind::Claude, &[]).id;
    c.hook(&id, "SessionStart", json!({}));
    let (old_hook, old) = open_dialog(&core, &mut c, &id, "ls");
    assert!(old < 1 << 53, "{old} does not fit in a JSON number");
    drop(old_hook);
    c.ok(Request::AnswerPermission { session: id.clone(), permission: old, answer: PermissionAnswer::Deny });
    drop(c);
    core.restart();

    let mut c = core.connect();
    let (_hook, new) = open_dialog(&core, &mut c, &id, "ls");
    assert_ne!(old, new);
    assert!(new < 1 << 53, "{new} does not fit in a JSON number");
    // The old button does nothing for the dialog of now.
    let error =
        c.error(Request::AnswerPermission { session: id, permission: old, answer: PermissionAnswer::Allow });
    assert!(error.contains("is over"), "{error}");
}

#[test]
fn a_claude_that_says_nothing_needs_the_user() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let silent = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let started = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    c.hook(&started.id, "SessionStart", json!({}));
    // The end of what ran before the core restarted.
    let (session, event) = (silent.id.clone(), "SessionEnd".into());
    c.ask(Request::Hook { session, run: Some(1), event, payload: json!({}) });
    let waiting = c.wait_session(&silent.id, Session::needs_user);
    assert!(waiting.live.message.unwrap().contains("trust"));
    // To look at the dialog does not answer it.
    c.error(Request::Seen { session: silent.id.clone(), since: waiting.live.since });
    assert!(c.snapshot().session(&silent.id).unwrap().needs_user());
    assert!(!c.snapshot().session(&started.id).unwrap().needs_user());
}

#[test]
fn a_turn_that_ended_waits_until_the_user_looks_at_it() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let id = c.start(directory(core.path("api")), SessionKind::Claude, &[]).id;
    let seen = |since| Request::Seen { session: id.clone(), since };
    let now = |c: &mut Client| c.snapshot().session(&id).unwrap().clone();
    let end_turn = |c: &mut Client| {
        c.hook(&id, "UserPromptSubmit", json!({}));
        thread::sleep(Duration::from_millis(5));
        c.hook(&id, "Stop", json!({"last_assistant_message": "Done."}));
        now(c)
    };
    c.hook(&id, "SessionStart", json!({}));
    let since = now(&mut c).live.since;
    assert!(c.error(seen(since)).contains("did not just end its turn"));

    let first = end_turn(&mut c);
    assert!(first.needs_user());
    c.ok(seen(first.live.since));
    c.ok(seen(first.live.since));
    let after = now(&mut c);
    assert!(!after.needs_user());
    assert_eq!((after.live.state, after.live.message.as_deref()), (Activity::Waiting, Some("Done.")));
    // Claude Code reminds of the same turn after a minute.
    c.hook(&id, "Notification", json!({"notification_type": "idle_prompt", "message": "waiting"}));
    assert!(!now(&mut c).needs_user());

    // The next turn waits again, also if what was seen before comes late.
    let second = end_turn(&mut c);
    assert!(second.needs_user());
    assert!(c.error(seen(first.live.since)).contains("something newer"));
    assert!(now(&mut c).needs_user());

    c.hook(&id, "UserPromptSubmit", json!({}));
    c.hook(&id, "Notification", json!({"notification_type": "permission_prompt", "message": "may I?"}));
    let asks = now(&mut c);
    assert_eq!(asks.live.state, Activity::Permission);
    assert!(c.error(seen(asks.live.since)).contains("did not just end its turn"));
    assert!(now(&mut c).needs_user());
}

#[test]
fn an_earlier_process_says_nothing_about_this_one() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let id = c.start(directory(core.path("api")), SessionKind::Claude, &[]).id;
    let run = |c: &mut Client| {
        c.wait_text(&id, "ready");
        let runs = std::fs::read_to_string(core.path("runs")).unwrap();
        runs.lines().last().unwrap().parse::<u64>().unwrap()
    };
    let hook = |c: &mut Client, run| {
        let session = id.clone();
        let payload = json!({"prompt": "hola"});
        c.ask(Request::Hook { session, run: Some(run), event: "UserPromptSubmit".into(), payload });
        c.snapshot().session(&id).unwrap().live.state
    };
    let first = run(&mut c);
    c.ok(Request::Kill { session: id.clone() });
    c.wait_session(&id, |s| !s.running());
    c.session(Request::Resume { session: id.clone(), size: Size::default() });
    let second = run(&mut c);
    assert_ne!(first, second);
    assert_eq!(hook(&mut c, first), Activity::Idle);
    let payload = json!({"model": {"display_name": "Opus"}});
    c.ok(Request::StatusLine { session: id.clone(), run: Some(first), payload });
    assert_eq!(c.snapshot().session(&id).unwrap().live.model, None);
    assert_eq!(hook(&mut c, second), Activity::Working);
}

#[test]
fn terminals_change_their_colors_while_they_run() {
    let mut core = Core::new();
    core.project();
    let mut c = core.connect();
    // Raw, so that what the terminal writes arrives without an Enter.
    let follow = r"stty raw -echo; printf '\033[?2031hready '; dd bs=1 count=9 2>/dev/null | od -An -c";
    let ask = r"stty raw -echo; printf '\033[?996n'; dd bs=1 count=9 2>/dev/null | od -An -c";
    let shell = |c: &mut Client, script| {
        c.start(directory(core.path("api")), SessionKind::Shell, &["sh", "-c", script]).id
    };
    let follows = shell(&mut c, follow);
    c.wait_text(&follows, "ready");
    c.ok(Request::SetColors { dark: false });
    c.wait_text(&follows, "9   9   7   ;   2   n");
    // Those that come later start with them, also after a restart.
    let later = shell(&mut c, ask);
    c.wait_text(&later, "9   9   7   ;   2   n");
    drop(c);
    core.restart();
    let mut c = core.connect();
    let restarted = c.start(directory(core.path("api")), SessionKind::Shell, &["sh", "-c", ask]).id;
    c.wait_text(&restarted, "9   9   7   ;   2   n");
}

#[test]
fn text_is_submitted_until_claude_takes_it() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let s = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    c.wait_text(&s.id, "ready");
    c.ok(Request::Send { session: s.id.clone(), text: "hola\nchau".into(), submit: true });
    let lines = || std::fs::read_to_string(core.path("input")).unwrap_or_default().lines().count();
    // One inside the paste, the Enter after it, and one more try.
    let end = Instant::now() + WAIT;
    while lines() < 3 {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(10));
    }
    c.hook(&s.id, "UserPromptSubmit", json!({}));
    let taken = lines();
    thread::sleep(Duration::from_millis(1700));
    assert_eq!(lines(), taken);
    c.wait_text(&s.id, "[200~hola");
}

#[test]
fn everything_comes_back_after_a_restart() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let talked = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let silent = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let shell = c.start(directory(core.path("web")), SessionKind::Shell, &["cat"]);
    let ended = c.start(directory(core.path("web")), SessionKind::Shell, &["true"]);
    c.wait_text(&talked.id, "ready");
    c.wait_text(&silent.id, "ready");
    c.wait_session(&ended.id, |s| !s.running());
    c.ok(Request::RenameSession { session: talked.id.clone(), name: Some(" arreglos ".into()) });
    c.ok(Request::SetUi { key: "layout".into(), value: json!({"tabs": [1]}) });
    let conversation = |s: &Session| s.claude_id.clone().unwrap();
    std::fs::write(core.path(&format!("claude/projects/x/{}.jsonl", conversation(&talked))), "").unwrap();
    assert!(c.error(Request::Shutdown { force: false }).contains("3 session(s) are running"));
    drop(c);
    core.stop();
    assert!(!core.path("core.sock").exists());

    core.start(Duration::from_secs(3600));
    let mut c = core.connect();
    // Without waiting: whoever connects finds everything in place.
    let back = c.snapshot().session(&talked.id).cloned().unwrap();
    assert!(back.running());
    assert_eq!((back.name.as_deref(), &back.claude_id), (Some("arreglos"), &talked.claude_id));
    c.wait_text(&talked.id, "ready");
    c.wait_text(&silent.id, "ready");
    let runs = core.claude_runs();
    assert_eq!(runs.len(), 4);
    let ran = |option: &str, s: &Session| {
        runs[2..].iter().any(|r| r.contains(&format!("{option} {}", conversation(s))))
    };
    // What the earlier ones still say must not pass for the new ones.
    let ids = std::fs::read_to_string(core.path("runs")).unwrap();
    let ids: std::collections::HashSet<_> = ids.lines().collect();
    assert_eq!(ids.len(), 4, "{ids:?}");
    assert!(ran("--resume", &talked) && ran("--session-id", &silent), "{runs:?}");
    // What it may run is of the core that runs now, not of the one that started it.
    let allowed = |r: &String| bc_core::ALLOWED_COMMANDS.iter().all(|command| r.contains(command));
    assert!(runs[2..].iter().all(allowed), "{runs:?}");

    assert_eq!(c.snapshot().session(&shell.id).unwrap().status, SessionStatus::Interrupted);
    assert_eq!(c.snapshot().session(&ended.id).unwrap().status, SessionStatus::Ended { code: 0 });
    assert_eq!(c.snapshot().projects, [project]);
    let ui = c.ask(Request::GetUi { key: "layout".into() });
    assert!(matches!(ui, Reply::Value(Some(v)) if v == json!({"tabs": [1]})));
    let size = Size::default();
    let again = c.session(Request::Resume { session: shell.id.clone(), size });
    assert!(again.running());
}

#[test]
fn subscribers_get_every_change_in_order() {
    let core = Core::new();
    let mut c = core.connect();
    let Reply::Snapshot(mut state) = c.ask(Request::Subscribe) else { panic!() };
    assert_eq!(state.projects, []);
    let project = core.project();
    let mut other = core.connect();
    let s = other.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["sh", "-c", "exit 1"]);
    other.wait_session(&s.id, |s| !s.running());
    other.project(Request::RenameProject { project: project.id, name: "otra".into() });
    other.ok(Request::DeleteProject { project: project.id });
    let last = other.snapshot();
    let mut seen_ended = false;
    while state.seq < last.seq {
        let event: Event = receive(&mut c.0).unwrap().unwrap();
        assert_eq!(event.seq, state.seq + 1);
        state.apply(event);
        seen_ended |= state.session(&s.id).is_some_and(|s| s.status == SessionStatus::Ended { code: 1 });
    }
    assert!(seen_ended);
    assert_eq!(state, last);
}

#[test]
fn a_client_that_does_not_read_does_not_stop_the_rest() {
    let core = Core::new();
    let project = core.project();
    let mut stuck = core.connect();
    stuck.0.set_read_timeout(None).unwrap();
    send(&mut stuck.0, &Request::Subscribe).unwrap();
    let mut c = core.connect();
    let s = c.start(directory(core.path("api")), SessionKind::Shell, &["sh", "-c", "yes; true"]);
    let _stuck_terminal = core.connect().attach(&s.id, 80, 24);
    for i in 0..3000 {
        c.project(Request::RenameProject {
            project: project.id,
            name: format!("nombre {i} {}", "x".repeat(200)),
        });
    }
    c.wait_text(&s.id, "y");
    // It was dropped: after what was already sent, the connection ends.
    // If it stayed open, its client would show an old state forever.
    let (ended, end) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut events = 0;
        while let Ok(Some(_)) = receive::<Value>(&mut stuck.0) {
            events += 1;
        }
        ended.send(events).unwrap();
    });
    let events = end.recv_timeout(Duration::from_secs(3)).expect("the connection stayed open");
    assert!(events < 3000, "{events}");
}

#[test]
fn ends_by_itself_only_when_nobody_needs_it() {
    let mut core = Core::new();
    core.stop();
    let idle = Duration::from_millis(300);
    core.start(idle);
    let mut c = core.connect();
    thread::sleep(idle * 2);
    core.project();
    let s = c.start(directory(core.path("api")), SessionKind::Shell, &["cat"]);
    drop(c);
    thread::sleep(idle * 2);
    let mut c = core.connect();
    c.ok(Request::Kill { session: s.id });
    drop(c);
    core.join();
}

#[test]
fn mistakes_are_explained() {
    let core = Core::new();
    let mut c = core.connect();
    let missing = NewFolder { path: core.path("no"), alias: None };
    let error = c.error(Request::CreateProject { name: "x".into(), folders: vec![missing] });
    assert!(error.contains("/no does not exist"), "{error}");
    let start = |path: &Path, args: &[&str]| {
        Request::StartSession(StartSession {
            place: Place::Directory(path.into()),
            kind: SessionKind::Shell,
            name: None,
            args: args.iter().map(|s| s.to_string()).collect(),
            size: Size::default(),
            beside: None,
        })
    };
    let error = c.error(start(&core.path("api"), &["cat"]));
    assert!(error.contains("bcode project new"), "{error}");
    core.project();
    let error = c.error(start(&core.path("api"), &["/no/such/program"]));
    assert!(error.contains("/no/such/program"), "{error}");
    assert_eq!(c.snapshot().sessions, []);
    for request in [
        Request::Kill { session: "zzzz".into() },
        Request::Hook { session: "zzzz".into(), run: None, event: "Stop".into(), payload: Value::Null },
        Request::Attach { session: "zzzz".into(), size: Size::default() },
    ] {
        assert!(c.error(request).contains("there is no session zzzz"));
    }
    // A request from a newer client.
    send(&mut c.0, &json!({"op": "teleport"})).unwrap();
    let reply: Reply = receive(&mut c.0).unwrap().unwrap();
    assert!(matches!(reply, Reply::Error(_)));
}
