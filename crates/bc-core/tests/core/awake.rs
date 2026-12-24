//! The keep-awake setting: the fake `caffeinate` of the harness records its
//! starts, and a test checks that its process is gone once it should be.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::json;

use crate::harness::{Client, Core, WAIT};

fn change(c: &mut Client, changes: serde_json::Value) {
    assert!(matches!(
        c.ask(Request::ChangeSettings { origin: Origin::default(), changes }),
        Reply::Settings(_)
    ));
}

/// The starts so far: `pid args` for each.
fn starts(core: &Core) -> Vec<String> {
    std::fs::read_to_string(core.path("awake")).unwrap_or_default().lines().map(str::to_owned).collect()
}

#[track_caller]
fn wait_starts(core: &Core, count: usize) -> u32 {
    let end = Instant::now() + WAIT;
    while starts(core).len() < count {
        assert!(Instant::now() < end, "no start: {:?}", starts(core));
        thread::sleep(Duration::from_millis(10));
    }
    let first = starts(core).remove(0);
    first.split(' ').next().unwrap().parse().unwrap()
}

/// Whether the process is there, a zombie included: `kill -0` finds those too.
fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Gone and reaped: the process is not there at all.
#[track_caller]
fn wait_gone(pid: u32) {
    let end = Instant::now() + WAIT;
    while alive(pid) {
        assert!(Instant::now() < end, "{pid} is still there");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Any change that publishes, so that the thread looks at the state again.
fn nudge(c: &mut Client) {
    change(c, json!({"agent_idle_minutes": 7}));
    change(c, json!({"agent_idle_minutes": 10}));
    thread::sleep(Duration::from_millis(100));
}

#[test]
fn a_running_session_starts_it_once_and_later_changes_do_not_start_it_again() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    change(&mut c, json!({"keep_awake": true}));
    c.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["cat"]);
    let pid = wait_starts(&core, 1);
    nudge(&mut c);
    assert_eq!(starts(&core).len(), 1);
    assert_eq!(starts(&core)[0], format!("{pid} -s -w {}", std::process::id()));
}

#[test]
fn switching_it_off_ends_it_and_it_is_reaped() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    change(&mut c, json!({"keep_awake": true}));
    c.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["cat"]);
    let pid = wait_starts(&core, 1);
    change(&mut c, json!({"keep_awake": false}));
    wait_gone(pid);
    // Off, with the session still running: it does not come back.
    nudge(&mut c);
    assert_eq!(starts(&core).len(), 1);
}

#[test]
fn without_work_it_is_not_started() {
    let core = Core::new();
    let mut c = core.connect();
    change(&mut c, json!({"keep_awake": true}));
    nudge(&mut c);
    assert!(starts(&core).is_empty());
}

#[test]
fn a_session_that_ends_ends_it() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    change(&mut c, json!({"keep_awake": true}));
    let s = c.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["cat"]);
    let pid = wait_starts(&core, 1);
    c.ok(Request::Kill { session: s.id.clone() });
    c.wait_session(&s.id, |s| !s.running());
    wait_gone(pid);
}

#[test]
fn a_core_that_stops_ends_it() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    change(&mut c, json!({"keep_awake": true}));
    c.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["cat"]);
    let pid = wait_starts(&core, 1);
    drop(c);
    core.stop();
    wait_gone(pid);
}

#[test]
fn an_import_that_turns_it_on_applies_at_once() {
    let core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    c.start(Place::Folder(project.folders[0].id), SessionKind::Shell, &["cat"]);
    let Reply::Text(text) = c.ask(Request::ExportConfig) else { panic!() };
    assert!(text.contains("keep_awake: false"), "{text}");
    let text = text.replace("keep_awake: false", "keep_awake: true");
    assert!(matches!(c.ask(Request::ImportConfig { origin: Origin::default(), text }), Reply::Imported(_)));
    wait_starts(&core, 1);
}
