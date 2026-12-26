//! One test because the client finds the core through `BC_HOME`, which is of
//! the whole process.
#![cfg(unix)]

use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use bc_client::{Client, RemoteTerminal, Update, call, watch};
use bc_core::Config;
use bc_proto::{NewFolder, Place, Reply, Request, SessionKind, Size, Snapshot, StartSession};
use bc_term::{Event, GridSize, Palette};

const WAIT: Duration = Duration::from_secs(10);

fn serve(home: &std::path::Path) -> thread::JoinHandle<anyhow::Result<()>> {
    let config = Config {
        home: home.into(),
        claude: vec!["false".into()],
        claude_dir: home.into(),
        shell: "/bin/sh".into(),
        bc: home.join("bcode"),
        // A login shell writes its history there.
        env: Some(vec![("HOME".into(), home.display().to_string())]),
        silent_start: WAIT,
        idle_timeout: Some(WAIT),
        settle: Duration::ZERO,
        clear_timeout: Duration::from_secs(8),
        telegram_api: "http://127.0.0.1:9".into(),
        caffeinate: None,
    };
    let core = thread::spawn(move || bc_core::serve(config, Duration::from_secs(3600)));
    let end = Instant::now() + WAIT;
    while Client::connect().is_err() {
        assert!(Instant::now() < end, "the core did not start");
        thread::sleep(Duration::from_millis(5));
    }
    core
}

/// Applies updates until `done`; `None` when disconnected.
fn follow(
    updates: &Receiver<Update>,
    state: &mut Option<Snapshot>,
    done: impl Fn(Option<&Snapshot>) -> bool,
) {
    while !done(state.as_ref()) {
        match updates.recv_timeout(WAIT).expect("an update") {
            Update::Running { .. } => {}
            Update::Snapshot(s) => *state = Some(s),
            Update::Event(e) => state.as_mut().unwrap().apply(e),
            Update::Disconnected(_) | Update::OtherVersion => *state = None,
        }
    }
}

#[test]
fn terminals_and_state_follow_the_core() {
    let dir = tempfile::Builder::new().prefix("bc").tempdir_in("/tmp").unwrap();
    // SAFETY: no other thread exists yet.
    unsafe { std::env::set_var("BC_HOME", dir.path()) };
    // It cannot be started here: there is no `bcode` next to the test.
    assert!(call(&Request::Snapshot).unwrap_err().to_string().contains("is missing"));

    let core = serve(dir.path());
    let (tx, updates) = channel();
    watch(move |update| tx.send(update).is_ok());
    let mut state = None;
    follow(&updates, &mut state, |s| s.is_some());

    let folders = vec![NewFolder { path: dir.path().into(), alias: None }];
    let Reply::Project(project) = call(&Request::CreateProject { name: "p".into(), folders }).unwrap() else {
        panic!()
    };
    let start = StartSession {
        place: Place::Folder(project.folders[0].id),
        kind: SessionKind::Shell,
        name: None,
        args: vec!["cat".into()],
        size: Size::default(),
        beside: None,
    };
    let Reply::Session(session) = call(&Request::StartSession(start)).unwrap() else { panic!() };
    follow(&updates, &mut state, |s| s.unwrap().session(&session.id).is_some());

    let attach = |size| {
        let (tx, events) = channel();
        let (lost_tx, lost) = channel();
        let sink = move |event| drop(tx.send(event));
        let on_lost = move || lost_tx.send(()).unwrap_or_default();
        let terminal = RemoteTerminal::attach(&session.id, size, Palette::DARK, 100, sink, on_lost);
        (terminal.unwrap(), events, lost)
    };
    let until = |terminal: &RemoteTerminal, what: &dyn Fn(&bc_term::Emulator) -> bool| {
        let end = Instant::now() + WAIT;
        while !what(&terminal.lock()) {
            assert!(Instant::now() < end, "{:?}", terminal.lock().text(0));
            thread::sleep(Duration::from_millis(5));
        }
    };
    let (first, first_events, _lost) = attach(GridSize::new(70, 10));
    first.write("ñandú\r");
    until(&first, &|e| e.text(0) == "ñandú\nñandú");
    assert_eq!(first_events.recv_timeout(WAIT), Ok(Event::Wake));
    first.resize(GridSize::new(90, 12));
    until(&first, &|e| e.size() == GridSize::new(90, 12));
    // A title and a query: the title arrives, and only the core answers.
    first.write("\x1b]2;título\x07\x1b[6n\r");
    let (second, events, lost) = attach(GridSize::new(70, 10));
    until(&second, &|e| e.text(0).starts_with("ñandú\nñandú"));
    let same = second.lock().frame(true);
    until(&first, &|e| e.frame(true) == same);

    // Dropping it only detaches.
    drop(first);
    assert!(state.as_ref().unwrap().session(&session.id).unwrap().running());

    // The core stops: the terminal and the state notice, and come back.
    call(&Request::Shutdown { force: true }).unwrap();
    core.join().unwrap().unwrap();
    lost.recv_timeout(WAIT).expect("the terminal to notice");
    assert!(!events.try_iter().any(|e| matches!(e, Event::Exit(_))));
    follow(&updates, &mut state, |s| s.is_none());
    let core = serve(dir.path());
    follow(&updates, &mut state, |s| s.is_some());
    assert_eq!(state.as_ref().unwrap().projects, [project]);

    let resume = Request::Resume { session: session.id.clone(), size: Size::default() };
    call(&resume).unwrap();
    let (third, events, _lost) = attach(GridSize::new(70, 10));
    // It is a login shell now. An end of input would exit with the status of the
    // last line of the user's profile.
    third.write("exit 7\r");
    while events.recv_timeout(WAIT).expect("the exit") != Event::Exit(7) {}
    call(&Request::Shutdown { force: false }).unwrap();
    core.join().unwrap().unwrap();
}
