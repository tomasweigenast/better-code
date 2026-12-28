use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use bc_store::Store;
use serde_json::{Value, json};

use crate::harness::{Client, Core, WAIT};

fn start(core: &Core, brief: &str, backend: Option<&str>) -> StartAgent {
    StartAgent {
        origin: Origin { directory: core.path("api"), ..Origin::default() },
        role: "implement".into(),
        brief: brief.into(),
        files: vec![],
        choice: AgentChoice { backend: backend.map(str::to_owned), ..AgentChoice::default() },
        notify: false,
    }
}

fn switch(agent: &Agent, backend: &str) -> Request {
    let choice = AgentChoice { backend: Some(backend.into()), ..AgentChoice::default() };
    Request::SwitchAgent { agent: agent.id.clone(), choice }
}

fn done(agent: &Agent) -> bool {
    agent.status == AgentStatus::Done
}

fn stalled(agent: &Agent) -> bool {
    agent.needs_user()
}

fn backend(c: &mut Client, name: &str, spec: Value) {
    c.ok(Request::SetBackend { name: name.into(), spec: Some(spec) });
}

/// Everything that a watcher receives until the end.
fn watch(core: &Core, id: &str) -> (Vec<What>, Agent, Option<String>) {
    let mut c = core.connect();
    assert_eq!(c.agent(Request::WatchAgent { agent: id.into() }).id, id);
    follow(c)
}

fn follow(mut c: Client) -> (Vec<What>, Agent, Option<String>) {
    let mut all = vec![];
    loop {
        let Some(Frame::Message(bytes)) = Frame::read(&mut c.0).unwrap() else { panic!("no end") };
        match serde_json::from_slice(&bytes).unwrap() {
            AgentUpdate::Entries(entries) => {
                assert!(entries.len() == 1 || bytes.len() < 400 << 10, "{} bytes", bytes.len());
                all.extend(entries.into_iter().map(|e| e.what));
            }
            AgentUpdate::End { agent, answer } => {
                assert_eq!(Frame::read(&mut c.0).unwrap(), None);
                return (all, *agent, answer);
            }
        }
    }
}

fn notes(entries: &[What]) -> Vec<&str> {
    let mut notes = vec![];
    for what in entries {
        if let What::Note { text } = what {
            notes.push(text.as_str());
        }
    }
    notes
}

fn alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid]).output().unwrap().status.success()
}

#[track_caller]
fn wait_dead(pid: &str) {
    let end = Instant::now() + WAIT;
    while alive(pid) {
        assert!(Instant::now() < end, "{pid} is alive");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_agent_from_start_to_end() {
    let mut core = Core::new();
    let project = core.project();
    core.script(
        "headless",
        r#"
echo "$@" > "$BC_HOME/headless-args"
echo "$BC_AGENT_ID,$BC_SESSION,$FROM_SHELL,${PATH%%:*},$PWD" > "$BC_HOME/env"
brief=$(cat); tool 'cargo test'; wait_for go; say "$brief"; answer 'All good'"#,
    );
    let mut c = core.connect();
    let session = c.start(Place::Directory(core.path("web")), SessionKind::Shell, &["cat"]).id;
    let mut request = start(&core, "\n  Fix it  \nplease", None);
    request.origin.session = Some(session.clone());
    let agent = c.agent(Request::StartAgent(request));
    assert_eq!(
        (agent.title.as_str(), agent.backend.as_str(), agent.project),
        ("Fix it", "claude", project.id)
    );
    assert_eq!((&agent.session, &agent.cwd), (&Some(session.clone()), &core.path("api")));
    let watcher = thread::scope(|scope| {
        let early = scope.spawn(|| watch(&core, &agent.id));
        c.wait_agent(&agent.id, |a| a.doing.as_deref() == Some("Bash: cargo test"));
        let env = format!("{},,sí,{},{}", agent.id, core.path("bin").display(), core.path("api").display());
        assert_eq!(core.read("env"), env);
        let args = core.read("headless-args");
        assert!(args.contains(&format!("--add-dir {}", core.path("web").display())), "{args}");
        assert!(args.contains(r#""attribution":{"commit":"","pr":"","sessionUrl":false}"#), "{args}");

        // Its session ends and is forgotten: it goes on.
        c.ok(Request::Kill { session: session.clone() });
        c.wait_session(&session, |s| !s.running());
        c.ok(Request::RemoveSession { session: session.clone() });
        assert_eq!(c.snapshot().agent(&agent.id).unwrap().session, None);
        core.touch("go");
        early.join().unwrap()
    });
    let (entries, last, answer) = watcher;
    assert_eq!((answer.as_deref(), &last.status, &last.doing), (Some("All good"), &AgentStatus::Done, &None));
    assert!(last.ended_at.is_some());
    assert!(
        matches!(&entries[0], What::Brief { role, text } if role == "implement" && text.contains("Fix it"))
    );
    assert!(matches!(&entries[1], What::Tool { name, .. } if name == "Bash"));
    assert!(matches!(&entries[2], What::Text { .. } | What::Output { .. }), "{entries:?}");
    assert_eq!(c.snapshot().agents, std::slice::from_ref(&last));
    drop(c);
    core.restart();
    // The model that the backend reported is kept in memory only: after a restart it is not known.
    let mut restored = last.clone();
    restored.used_model = None;
    assert_eq!(core.connect().snapshot().agents, std::slice::from_ref(&restored));
    assert_eq!(watch(&core, &agent.id), (entries, restored, answer));
}

#[test]
fn a_fallback_takes_over() {
    let core = Core::new();
    core.project();
    core.script("headless", "cat > /dev/null; answer fine");
    let mut c = core.connect();
    let mut broken = core.script("broken", "echo oops >&2; exit 3");
    broken["fallback"] = json!(["claude"]);
    backend(&mut c, "broken", broken);
    let mut request = start(&core, "x", Some("broken"));
    request.choice.model = Some("big".into());
    let agent = c.agent(Request::StartAgent(request));
    assert_eq!(agent.model.as_deref(), Some("big"));
    let (entries, agent, answer) = watch(&core, &agent.id);
    assert_eq!((agent.backend.as_str(), &agent.model, answer.as_deref()), ("claude", &None, Some("fine")));
    assert!(notes(&entries)[0].ends_with("claude goes on."), "{entries:?}");

    core.script("headless", "echo bad >&2; exit 4");
    let agent = c.agent(Request::StartAgent(start(&core, "x", Some("broken"))));
    let (_, agent, answer) = watch(&core, &agent.id);
    let AgentStatus::Failed { error } = agent.status else { panic!("{agent:?}") };
    assert!(error.contains("oops") && error.contains("bad") && answer.is_none(), "{error}");
}

#[test]
fn the_user_replaces_an_agent_that_hangs() {
    let mut core = Core::new();
    core.stop();
    // Enough for its script to start on a busy machine.
    core.idle_timeout = Duration::from_millis(1500);
    core.start(Duration::from_secs(3600));
    core.project();
    core.script(
        "headless",
        r#"cat > /dev/null
line '{"type":"tool_use","id":"t","name":"Bash","input":{"command":"make world","timeout":100}}'
exec sleep 1000"#,
    );
    let mut c = core.connect();
    let mut other = core.script("other", r#"cat > "$BC_HOME/handoff"; echo done"#);
    other["args"].as_array_mut().unwrap().push("{effort}".into());
    other["efforts"] = json!(["fast"]);
    backend(&mut c, "other", other);
    let agent = c.agent(Request::StartAgent(start(&core, "THE BRIEF", None)));
    let hung = c.wait_agent(&agent.id, stalled);
    assert!(
        matches!(&hung.status, AgentStatus::Stalled { reason: StallReason::Silent, detail } if detail.contains("no output"))
    );
    // Its command never got a result, but nothing of it runs: there is nothing to stop.
    let stop = Request::StopCommand { origin: Origin::default(), agent: agent.id.clone(), tool: None };
    let Reply::Text(text) = c.ask(stop) else { panic!() };
    assert!(text.starts_with("the agent stalled"), "{text}");
    // It waits, and a wrong choice changes nothing.
    assert!(c.error(switch(&agent, "nope")).contains("unknown backend \"nope\""));
    let choice = AgentChoice { backend: Some("other".into()), effort: Some("slow".into()), model: None };
    let error = c.error(Request::SwitchAgent { agent: agent.id.clone(), choice });
    assert!(error.contains("unsupported effort \"slow\" (allowed: fast)"), "{error}");
    assert!(c.error(Request::RemoveAgent { agent: agent.id.clone() }).contains("is working"));
    assert_eq!(c.snapshot().agent(&agent.id), Some(&hung));

    c.ok(switch(&agent, " other "));
    let (entries, last, answer) = watch(&core, &agent.id);
    assert_eq!(
        (last.id.as_str(), last.backend.as_str(), answer.as_deref()),
        (&*agent.id, "other", Some("done"))
    );
    let handoff = std::fs::read_to_string(core.path("handoff")).unwrap();
    for part in ["THE BRIEF", "claude", "stopped responding", "Bash: make world"] {
        assert!(handoff.contains(part), "no {part:?} in {handoff}");
    }
    let notes = notes(&entries);
    assert!(notes[0].contains("stopped responding"), "{notes:?}");
    assert_eq!(notes[1], "The user handed the work over to other");
    assert!(c.error(switch(&agent, "other")).contains("is not working any more"));
    assert!(
        c.error(switch(&Agent { id: "zzzz".into(), ..agent }, "other")).contains("there is no agent zzzz")
    );
}

#[test]
fn the_user_replaces_an_agent_that_works() {
    let core = Core::new();
    core.project();
    core.script("headless", r#"cat > /dev/null; echo $$ > "$BC_HOME/pid"; tool ls; exec sleep 1000"#);
    let mut c = core.connect();
    let other =
        core.script("other", r#"cat > "$BC_HOME/handoff"; echo $$ > "$BC_HOME/other"; exec sleep 1000"#);
    backend(&mut c, "other", other);
    let agent = c.agent(Request::StartAgent(start(&core, "THE BRIEF", None)));
    let pid = core.read("pid");
    c.wait_agent(&agent.id, |a| a.doing.is_some());
    // It asked something that nobody will want to know.
    let origin = Origin { agent: Some(agent.id.clone()), ..Origin::default() };
    let q = c.question(Request::Ask { origin, text: "Why?".into(), choices: None, risks: None });
    assert_eq!(q.agent.as_ref(), Some(&agent.id));
    c.ok(switch(&agent, "other"));
    let other = core.read("other");
    wait_dead(&pid);
    assert!(std::fs::read_to_string(core.path("handoff")).unwrap().contains("the user chose another agent"));
    let now = c.snapshot();
    let now = (now.agent(&agent.id).unwrap().clone(), now.questions);
    assert_eq!((now.0.backend.as_str(), &now.0.status, now.1), ("other", &AgentStatus::Running, vec![]));
    // And back, to the end.
    core.script("headless", "cat > /dev/null; answer back");
    c.ok(switch(&agent, "claude"));
    let (_, last, answer) = watch(&core, &agent.id);
    assert_eq!((last.backend.as_str(), answer.as_deref()), ("claude", Some("back")));
    wait_dead(&other);
}

#[test]
fn stopping_ends_everything_that_it_started() {
    let mut core = Core::new();
    core.project();
    let script = r#"
cat > /dev/null
sh -c 'trap "" TERM; echo $$ > "$BC_HOME/child"; while :; do sleep 0.1; done' &
exec sleep 1000"#;
    core.script("headless", script);
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let child = core.read("child");
    c.ok(Request::StopAgent { agent: agent.id.clone() });
    let (_, last, answer) = watch(&core, &agent.id);
    assert_eq!((last.status, answer), (AgentStatus::Stopped, None));
    wait_dead(&child);
    assert!(c.error(Request::StopAgent { agent: agent.id.clone() }).contains("is not working any more"));
    c.ok(Request::RemoveAgent { agent: agent.id.clone() });
    assert_eq!(c.snapshot().agents, []);
    assert!(c.error(Request::WatchAgent { agent: agent.id.clone() }).contains("there is no agent"));
    assert!(c.error(Request::RemoveAgent { agent: agent.id }).contains("there is no agent"));

    // One that waits for the user.
    drop(c);
    core.stop();
    core.idle_timeout = Duration::from_millis(200);
    core.start(Duration::from_secs(3600));
    core.script("headless", "exec sleep 1000");
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    c.wait_agent(&agent.id, stalled);
    c.ok(Request::StopAgent { agent: agent.id.clone() });
    c.wait_agent(&agent.id, |a| a.status == AgentStatus::Stopped);
}

#[test]
fn agents_are_work_for_the_core() {
    let mut core = Core::new();
    let project = core.project();
    core.stop();
    let idle = Duration::from_millis(100);
    core.start(idle);
    core.script("headless", r#"cat > /dev/null; echo $$ > "$BC_HOME/pid"; wait_for go; answer ok"#);
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let session = c.start(Place::Directory(core.path("web")), SessionKind::Shell, &["cat"]).id;
    let error = c.error(Request::Shutdown { force: false });
    assert_eq!(error, "1 session(s) are running and 1 agent(s) are working");
    c.ok(Request::Kill { session: session.clone() });
    c.wait_session(&session, |s| !s.running());
    let error = c.error(Request::Shutdown { force: false });
    assert_eq!(error, "1 agent(s) are working");
    let error = c.error(Request::DeleteProject { project: project.id });
    assert!(error.contains("1 agent(s) at work"), "{error}");
    drop(c);
    thread::sleep(idle * 4);
    assert!(core.connect().snapshot().agent(&agent.id).unwrap().active());
    core.touch("go");
    core.join();
    core.start(Duration::from_secs(3600));
    let mut c = core.connect();
    assert!(done(c.snapshot().agent(&agent.id).unwrap()));

    // It is interrupted when the core stops, and its watchers know.
    std::fs::remove_file(core.path("pid")).unwrap();
    let stubborn = r#"cat > /dev/null; trap "" TERM; echo $$ > "$BC_HOME/pid"; while :; do sleep 0.1; done"#;
    core.script("headless", stubborn);
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let pid = core.read("pid");
    let mut watcher = core.connect();
    watcher.agent(Request::WatchAgent { agent: agent.id.clone() });
    drop(c);
    core.stop();
    assert!(!alive(&pid), "it ends before the core does");
    assert_eq!(follow(watcher).1.status, AgentStatus::Interrupted);
    core.start(Duration::from_secs(3600));
    let agent = core.connect().snapshot().agent(&agent.id).unwrap().clone();
    assert_eq!(agent.status, AgentStatus::Interrupted);
    core.connect().ok(Request::DeleteProject { project: project.id });
    assert_eq!(core.connect().snapshot().agents, []);
}

#[test]
fn what_a_core_that_was_killed_leaves() {
    let mut core = Core::new();
    let project = core.project();
    core.stop();
    let store = Store::open(&core.path("bc.db")).unwrap();
    let agent = |id: &str, status, ended_at| Agent {
        id: id.into(),
        project: project.id,
        session: None,
        role: "review".into(),
        title: "x".into(),
        cwd: core.path("api"),
        backend: "claude".into(),
        model: None,
        effort: None,
        status,
        plan: None,
        doing: None,
        used_model: None,
        usage: Usage::default(),
        started_at: now(),
        ended_at,
        stalled_at: None,
        background: vec![],
        waits: false,
        delegated: Default::default(),
    };
    for i in 0..60 {
        store
            .add_agent(&agent(&format!("old{i:02}"), AgentStatus::Done, Some(now() - 1000 + i)), "x")
            .unwrap();
    }
    let stall = AgentStatus::Stalled { reason: StallReason::UsageLimit, detail: "x".into() };
    store.add_agent(&agent("runs", AgentStatus::Running, None), "x").unwrap();
    store.add_agent(&agent("hung", stall, None), "x").unwrap();
    let entry = Entry { at: 5, what: What::Text { text: "half".into() } };
    store.add_entries("runs", 0, std::slice::from_ref(&entry)).unwrap();
    let question = Question {
        id: 0,
        project: project.id,
        session: None,
        agent: Some("runs".into()),
        text: "Why?".into(),
        choices: None,
        asked_at: now(),
    };
    let question = store.add_question(question).unwrap().id;
    drop(store);

    core.start(Duration::from_secs(3600));
    let mut c = core.connect();
    let now = c.snapshot();
    assert_eq!((now.agents.len(), now.questions.len()), (50, 0));
    for id in ["runs", "hung"] {
        assert_eq!(now.agent(id).unwrap().status, AgentStatus::Interrupted);
    }
    assert!(c.error(Request::WaitAnswer { question, millis: 0 }).contains("was dismissed"));
    let (entries, last, answer) = watch(&core, "runs");
    assert_eq!((entries, last.status, answer), (vec![entry.what], AgentStatus::Interrupted, None));
    // One that is no longer shown is still there.
    assert!(now.agent("old00").is_none() && now.agent("old12").is_some());
    assert!(done(&watch(&core, "old00").1));

    // Another one that ends takes the place of the oldest.
    let mut events = core.connect();
    let Reply::Snapshot(mut state) = events.ask(Request::Subscribe) else { panic!() };
    core.script("headless", "answer ok");
    let new = c.agent(Request::StartAgent(start(&core, "x", None))).id;
    while !state.agent(&new).is_some_and(done) || state.agent("old12").is_some() {
        state.apply(receive(&mut events.0).unwrap().unwrap());
    }
    assert_eq!(state.agents.len(), 50);
    c.ok(Request::RemoveAgent { agent: "old00".into() });
}

#[test]
fn every_watcher_gets_everything_in_order() {
    const LINES: usize = 20_000;
    let core = Core::new();
    core.project();
    let script = r#"
cat > /dev/null
awk 'BEGIN { for (i = 0; i < 10000; i++) printf "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"%d %0200d\"}]}}\n", i, 0 }'
echo x > "$BC_HOME/half"; wait_for go
awk 'BEGIN { for (i = 10000; i < 20000; i++) printf "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"%d %0200d\"}]}}\n", i, 0 }'
answer ok"#;
    core.script("headless", script);
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    // It does not read, and delays nobody.
    let mut stuck = core.connect();
    stuck.agent(Request::WatchAgent { agent: agent.id.clone() });
    let check = |(entries, last, _): (Vec<What>, Agent, Option<String>)| {
        assert!(done(&last), "{last:?}");
        let number = |what: &What| match what {
            What::Text { text } => text.split(' ').next()?.parse::<usize>().ok(),
            _ => None,
        };
        assert!(entries.iter().filter_map(number).eq(0..LINES));
    };
    thread::scope(|scope| {
        let early: Vec<_> = (0..3).map(|_| scope.spawn(|| watch(&core, &agent.id))).collect();
        core.read("half");
        let middle = scope.spawn(|| watch(&core, &agent.id));
        core.touch("go");
        let late = scope.spawn(|| {
            core.connect().wait_agent(&agent.id, done);
            watch(&core, &agent.id)
        });
        early.into_iter().chain([middle, late]).for_each(|watcher| check(watcher.join().unwrap()));
    });
    check(follow(stuck));
}

#[test]
fn a_watcher_that_left_does_not_keep_the_core() {
    let mut core = Core::new();
    core.project();
    core.stop();
    core.start(Duration::from_millis(100));
    core.script("headless", r#"cat > /dev/null; echo x > "$BC_HOME/runs"; wait_for go; answer ok"#);
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    c.agent(Request::WatchAgent { agent: agent.id });
    core.read("runs");
    drop(c);
    core.touch("go");
    core.join();
}

#[test]
fn waiting_for_the_user_is_not_hanging() {
    let mut core = Core::new();
    core.stop();
    core.idle_timeout = Duration::from_millis(700);
    core.start(Duration::from_secs(3600));
    core.project();
    core.script("headless", r#"cat > /dev/null; echo x > "$BC_HOME/runs"; wait_for go; answer ok"#);
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let origin = Origin { agent: Some(agent.id.clone()), ..Origin::default() };
    let q =
        c.question(Request::Ask { origin: origin.clone(), text: "Why?".into(), choices: None, risks: None });
    core.read("runs");
    // The time that has to pass is what this is about.
    thread::sleep(Duration::from_millis(1700));
    assert_eq!(c.snapshot().agent(&agent.id).unwrap().status, AgentStatus::Running);
    let note = Request::AddNote {
        origin: origin.clone(),
        note: NewNote { title: "x".into(), ..NewNote::default() },
    };
    let Reply::Notes(notes) = c.ask(note) else { panic!() };
    assert_eq!((notes[0].author.as_str(), notes[0].agent.as_ref()), ("implement (claude)", Some(&agent.id)));
    c.ok(Request::Answer { question: q.id, answer: Answer::text("Because") });
    core.touch("go");
    c.wait_agent(&agent.id, done);
    let error =
        c.error(Request::Ask { origin: origin.clone(), text: "Why?".into(), choices: None, risks: None });
    assert!(error.contains("has ended"), "{error}");
    let mut request = start(&core, "x", None);
    request.origin = origin;
    assert_eq!(c.error(Request::StartAgent(request)), "delegated agents cannot delegate further");
}

#[test]
fn an_acp_agent_asks_for_permission() {
    let core = Core::new();
    core.project();
    let script = r#"
expect() { read -r line || exit 8; case "$line" in *"$1"*) ;; *) echo "expected $1, got $line" >&2; exit 7;; esac; }
reply() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$1" "$2"; }
request() { printf '{"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{"sessionId":"s","toolCall":{"kind":"execute","rawInput":{"command":"make","cwd":"/x"}},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}}\n'; }
expect initialize; reply 1 '{"protocolVersion":1}'
expect session/new; reply 2 '{"sessionId":"s"}'
expect set_mode; reply 3 '{}'
expect session/prompt
request; expect '"optionId":"once"'
request; expect '"optionId":"no"'
request; expect never"#;
    let mut spec = core.script("acp", script);
    spec["transport"] = "acp".into();
    let mut c = core.connect();
    backend(&mut c, "acp", spec);
    let agent = c.agent(Request::StartAgent(start(&core, "x", Some("acp"))));
    let mut last = 0;
    let mut asked = |c: &mut Client| {
        let q = c.wait(|s| s.questions.iter().any(|q| q.id > last)).questions.remove(0);
        last = q.id;
        q
    };
    let q = asked(&mut c);
    assert_eq!((q.agent.as_ref(), q.text.contains("\n    make")), (Some(&agent.id), true), "{q:?}");
    let choices = q.choices.unwrap();
    assert_eq!(
        (choices.options.as_slice(), choices.recommended),
        (&["Allow once".into(), "Deny".into()][..], 1)
    );
    c.ok(Request::Answer { question: q.id, answer: Answer::option(0) });
    // Only the option allows it, whatever else is written.
    let q = asked(&mut c);
    let other = Answer { other: "Allow once".into(), ..Answer::default() };
    c.ok(Request::Answer { question: q.id, answer: other });
    let q = asked(&mut c);
    c.ok(Request::StopAgent { agent: agent.id.clone() });
    let (entries, last, _) = watch(&core, &agent.id);
    assert_eq!(last.status, AgentStatus::Stopped);
    let notes = notes(&entries);
    assert!(notes[0].starts_with("Approved once (by the user)"), "{notes:?}");
    assert!(notes[1].starts_with("Denied (by the user)"), "{notes:?}");
    assert!(c.error(Request::WaitAnswer { question: q.id, millis: 0 }).contains("was dismissed"));
}

#[test]
fn agents_that_only_read() {
    let core = Core::new();
    core.project();
    std::fs::write(core.path("api/a.rs"), "fn secret() {}").unwrap();
    core.script("headless", r#"cat > "$BC_HOME/brief"; pwd > "$BC_HOME/place"; ls; answer ok"#);
    let mut c = core.connect();
    let mut request = start(&core, "What does it do?", None);
    request.role = "read".into();
    assert!(c.error(Request::StartAgent(request.clone())).contains("needs files"));
    request.files = vec!["../web/x".into()];
    assert!(c.error(Request::StartAgent(request.clone())).contains("x"));
    request.files = vec!["a.rs".into()];
    let agent = c.agent(Request::StartAgent(request.clone()));
    assert_eq!(agent.title, "What does it do?");
    c.wait_agent(&agent.id, done);
    let brief = std::fs::read_to_string(core.path("brief")).unwrap();
    assert!(brief.contains("What does it do?") && brief.contains("fn secret() {}"), "{brief}");

    request.role = "analyze".into();
    request.files.clear();
    // The folder needs no repository.
    assert!(!core.path("api/.git").exists());
    let agent = c.agent(Request::StartAgent(request));
    assert_eq!(agent.cwd, core.path("api"));
    let (entries, agent, _) = watch(&core, &agent.id);
    assert!(done(&agent) && entries.iter().any(|e| matches!(e, What::Output { text } if text == "a.rs\n")));
    let place = std::path::PathBuf::from(core.read("place"));
    assert_ne!(place, core.path("api"));
    let end = Instant::now() + WAIT;
    while place.exists() {
        assert!(Instant::now() < end, "the copy is still there");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn backends_are_configured_and_checked() {
    let mut core = Core::new();
    let mut c = core.connect();
    let names = |c: &mut Client| match c.ask(Request::Backends) {
        Reply::Backends(infos) => infos.into_iter().map(|b| b.name).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let set = |name: &str, spec: Option<Value>| Request::SetBackend { name: name.into(), spec };
    assert_eq!(names(&mut c), ["claude"]);
    c.ok(set("gemini", Some("gemini".into())));
    c.ok(set("ax", Some(json!({"command": "x", "fallback": ["gemini"]}))));
    for (name, spec, message) in [
        ("b", Some(json!("nope")), "there is no preset \"nope\" (available: "),
        ("b", Some(json!({"command": "x", "typo": 1})), "backend b: unknown field `typo`"),
        ("b", Some(json!({})), "backend b: command is required"),
        ("b", Some(json!({"command": "x", "fallback": ["z"]})), "unknown fallback \"z\""),
        ("B b", Some(json!({"command": "x"})), "backend name \"B b\""),
        ("claude", None, "is built in"),
        ("b", None, "there is no backend \"b\""),
        ("gemini", None, "backend ax uses gemini as a fallback"),
    ] {
        let error = c.error(set(name, spec));
        assert!(error.contains(message), "{error}");
    }
    drop(c);
    core.restart();
    let mut c = core.connect();
    assert_eq!(names(&mut c), ["claude", "ax", "gemini"]);
    c.ok(set("ax", None));
    c.ok(set("gemini", None));
    assert_eq!(names(&mut c), ["claude"]);
}

#[test]
fn wrong_agents_are_not_started() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let mut fails = |change: &dyn Fn(&mut StartAgent), message: &str| {
        let mut request = start(&core, "x", None);
        change(&mut request);
        let error = c.error(Request::StartAgent(request));
        assert!(error.contains(message), "{error}");
    };
    fails(&|s| s.role = "nope".into(), "unknown role \"nope\" (available: review, tests, ");
    fails(&|s| s.role = "merge".into(), "unknown role \"merge\"");
    fails(&|s| s.brief = " \n".into(), "the brief is empty");
    fails(&|s| s.choice.backend = Some("nope".into()), "unknown backend");
    fails(&|s| s.choice.effort = Some("huge".into()), "unsupported effort");
    fails(&|s| s.origin.directory = "/".into(), "not in any project");
    fails(&|s| s.origin.agent = Some("gone".into()), "cannot delegate further");
    assert_eq!(c.snapshot().agents, []);
    // One that cannot even run.
    backend(&mut c, "missing", json!({"command": "/no/such/program"}));
    let agent = c.agent(Request::StartAgent(start(&core, "x", Some("missing"))));
    let (_, agent, _) = watch(&core, &agent.id);
    assert!(matches!(&agent.status, AgentStatus::Failed { error } if error.contains("/no/such/program")));
}

/// What Claude Code tells of a command that it sent to the background, and of
/// the end of the turn, when only that command is left.
#[test]
fn a_command_in_the_background_is_seen_and_stopped_and_there_is_no_ok_until_then() {
    let core = Core::new();
    core.project();
    core.script(
        "headless",
        r#"
cat > /dev/null
line '{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 1000"}}'
sh -c "eval 'sleep 1000' < /dev/null; true" &
echo $! > "$BC_HOME/command"
event() { printf '%s\n' "$1"; }
event '{"type":"system","subtype":"task_started","task_id":"b1","tool_use_id":"t1","description":"sleep"}'
event '{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"b1","task_type":"local_bash","description":"sleep"}]}'
event '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"moved to the background (ID: b1)"}]}}'
answer "first"
wait_for stopped
event '{"type":"system","subtype":"background_tasks_changed","tasks":[]}'
wait_for end
answer "went on"
"#,
    );
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let waiting = c.wait_agent(&agent.id, |agent| agent.waits);
    assert_eq!(waiting.status, AgentStatus::Running, "its first answer is not the end");
    let [command] = &waiting.background[..] else { panic!("{:?}", waiting.background) };
    assert_eq!((command.tool.as_deref(), &*command.command), (Some("t1"), "sleep 1000"));

    let origin = Origin { agent: Some(agent.id.clone()), directory: core.path("api"), ..Origin::default() };
    let result = |kind| Request::AddNote {
        origin: origin.clone(),
        note: NewNote { kind, title: "42 pass".into(), body: String::new() },
    };
    let refused = c.error(result(NoteKind::ResultOk));
    assert!(refused.contains("still runs in the background") && refused.contains("sleep 1000"), "{refused}");
    assert!(
        !matches!(c.ask(result(NoteKind::ResultFail)), Reply::Error(_)),
        "what fails can be told at once"
    );

    let tool = Some("t1".to_owned());
    let stop = Request::StopCommand { origin: Origin::default(), agent: agent.id.clone(), tool };
    let Reply::Text(text) = c.ask(stop) else { panic!() };
    assert!(text.starts_with("command stopped"), "{text}");
    let pid = core.read("command");
    let end = Instant::now() + WAIT;
    while !gone(&pid) {
        assert!(Instant::now() < end, "the command {pid} is alive");
        thread::sleep(Duration::from_millis(10));
    }
    core.touch("stopped");
    c.wait_agent(&agent.id, |agent| !agent.waits && agent.background.is_empty());
    assert!(!matches!(c.ask(result(NoteKind::ResultOk)), Reply::Error(_)));
    core.touch("end");
    let (_, last, answer) = watch(&core, &agent.id);
    assert_eq!((last.status, answer.as_deref()), (AgentStatus::Done, Some("went on")));
}

/// Whether a process is gone, or only a zombie that its parent did not reap yet.
fn gone(pid: &str) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    stat.is_empty() || stat.starts_with('Z')
}

#[test]
fn a_user_stops_one_command_and_the_agent_goes_on() {
    let core = Core::new();
    core.project();
    core.script(
        "headless",
        r#"
cat > /dev/null
line '{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 1000"}}'
sh -c 'sleep 1000; true' &
echo $! > "$BC_HOME/command"
wait_for stopped
printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"Exit code 143","is_error":true}]}}'
answer "went on"
"#,
    );
    let mut c = core.connect();
    let agent = c.agent(Request::StartAgent(start(&core, "x", None)));
    let command = core.read("command");

    // An agent may not stop its own command, nor the ones of another agent.
    let by_agent = Origin { agent: Some(agent.id.clone()), ..Origin::default() };
    let refused = c.error(Request::StopCommand { origin: by_agent, agent: agent.id.clone(), tool: None });
    assert!(refused.contains("only the user can stop a command"), "{refused}");

    // The tool call reaches the core a moment after its command starts.
    let end = Instant::now() + WAIT;
    let text = loop {
        let request = Request::StopCommand { origin: Origin::default(), agent: agent.id.clone(), tool: None };
        match c.ask(request) {
            Reply::Text(text) if text.starts_with("command stopped") => break text,
            Reply::Text(_) if Instant::now() < end => thread::sleep(Duration::from_millis(20)),
            other => panic!("{other:?}"),
        }
    };
    assert!(text.contains("processes"), "{text}");
    let end = Instant::now() + WAIT;
    while !gone(&command) {
        assert!(Instant::now() < end, "the command {command} is alive");
        thread::sleep(Duration::from_millis(10));
    }
    core.touch("stopped");

    let (what, last, answer) = watch(&core, &agent.id);
    assert_eq!((last.status, answer.as_deref()), (AgentStatus::Done, Some("went on")));
    let stopped = what
        .iter()
        .any(|w| matches!(w, What::Note { text } if text.starts_with("The user stopped this command")));
    assert!(stopped, "the transcript says that the user stopped it");
    assert!(
        what.iter().any(|w| matches!(w, What::ToolResult { error: true, .. })),
        "the agent got its failed command"
    );

    // Once the agent is over there is nothing to stop.
    let request = Request::StopCommand { origin: Origin::default(), agent: agent.id, tool: None };
    assert!(matches!(c.ask(request), Reply::Text(_)));
}
