//! Processes that do not behave.

use std::thread;
use std::time::{Duration, Instant};

use bc_agents::{Cancel, Event, RunError};
use bc_proto::What;

use crate::fake::{Fake, alive};

const SOON: Duration = Duration::from_secs(5);

#[test]
fn what_it_leaves_running_does_not_hold_us() {
    let fake = Fake::text("cat >/dev/null; sleep 60 & echo $! > child; echo done");
    let start = Instant::now();
    assert_eq!(fake.run().text(), "done");
    assert!(start.elapsed() < SOON);
    assert!(!alive(&fake.read("child")), "it is still there");
}

#[test]
fn what_it_leaves_writing_does_not_hold_us() {
    let fake = Fake::text("cat >/dev/null; (while :; do echo noise; sleep 0.01; done) & echo done");
    let start = Instant::now();
    assert!(fake.run().text().contains("done"));
    assert!(start.elapsed() < SOON);
}

#[test]
fn what_leaves_the_group_does_not_hold_us() {
    let daemon =
        "use POSIX; exit if fork; POSIX::setsid(); open F, '>', 'child'; print F $$; close F; sleep 60";
    let fake = Fake::text(&format!("cat >/dev/null; perl -e \"{}\"; echo done", daemon.replace('$', "\\$")));
    let start = Instant::now();
    assert_eq!(fake.run().text(), "done");
    assert!(start.elapsed() < SOON);
    // It is not ours any more: only the test ends it.
    let child = fake.read("child");
    assert!(std::process::Command::new("kill").arg(&child).status().unwrap().success());
}

#[test]
fn ignoring_to_be_asked_to_end() {
    let fake = Fake::text(
        "trap '' TERM; echo $$ > parent; (trap '' TERM; sleep 60) & echo $! > child; echo ready; while :; do sleep 1; done",
    );
    let cancel = Cancel::new();
    let start = Instant::now();
    let done = fake.run_with(&cancel, |event| {
        if matches!(event, Event::Entry(entry) if matches!(entry.what, What::Output { .. })) {
            cancel.cancel();
        }
    });
    assert_eq!(done.result, Err(RunError::Cancelled));
    assert!(start.elapsed() >= fake.request.kill_grace && start.elapsed() < SOON);
    assert_eq!(fake.read("parent"), done.started[0].0.to_string());
    assert!(!alive(&fake.read("parent")) && !alive(&fake.read("child")));
}

#[test]
fn time_to_say_goodbye() {
    let mut fake = Fake::text("trap 'echo bye > bye; exit' TERM; echo ready; while :; do sleep 0.01; done");
    fake.request.kill_grace = SOON;
    let cancel = Cancel::new();
    let start = Instant::now();
    let done = fake.run_with(&cancel, |event| {
        if matches!(event, Event::Entry(entry) if matches!(entry.what, What::Output { .. })) {
            cancel.cancel();
        }
    });
    assert_eq!(done.result, Err(RunError::Cancelled));
    assert_eq!(fake.read("bye"), "bye");
    assert!(start.elapsed() < SOON);
}

#[test]
fn cancelled_from_another_thread_while_silent() {
    let fake = Fake::claude("exec sleep 60");
    let cancel = Cancel::new();
    let start = Instant::now();
    let done = thread::scope(|scope| {
        let other = cancel.clone();
        scope.spawn(move || {
            thread::sleep(Duration::from_millis(100));
            other.cancel();
        });
        fake.run_with(&cancel, |_| {})
    });
    assert_eq!(done.result, Err(RunError::Cancelled));
    assert!(start.elapsed() < SOON && !alive(&done.started[0].0.to_string()));
}

#[test]
fn cancelled_before_it_starts() {
    let fake = Fake::text("echo ran > ran");
    let cancel = Cancel::new();
    cancel.cancel();
    let done = fake.run_with(&cancel, |_| {});
    assert_eq!(done.result, Err(RunError::Cancelled));
    assert!(done.started.is_empty() && done.entries.is_empty() && fake.read("ran").is_empty());
}

#[test]
fn a_long_brief_that_nobody_reads() {
    let megabyte = "x".repeat(1 << 20);
    // It writes more than fits in a pipe before reading, or never reads.
    let write = "head -c 1000000 /dev/zero | tr '\\0' 'y'";
    for (read, extra) in [("cat | wc -c", 1 << 20), ("true", 0)] {
        let mut fake = Fake::text(&format!("{write}; echo; {read}"));
        fake.request.brief = megabyte.clone();
        let done = fake.run();
        let (output, count) = done.text().split_once('\n').unwrap_or((done.text(), "0"));
        assert_eq!(output.len(), 1_000_000);
        assert_eq!(count.trim().parse::<usize>().unwrap(), extra);
    }
}

#[test]
fn text_that_is_not_utf8_nor_ends_in_a_new_line() {
    let fake = Fake::text(r"cat >/dev/null; printf 'a\377b\303'");
    assert_eq!(fake.run().text(), "a\u{fffd}b\u{fffd}");
    let fake = Fake::claude(r#"cat >/dev/null; printf '{"type":"result","result":"a\377"}'"#);
    assert_eq!(fake.run().text(), "a\u{fffd}");
}

#[test]
fn enormous_lines() {
    let line = |megabytes: usize| {
        format!(
            r#"printf '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t","content":"'
head -c {} /dev/zero | tr '\0' 'x'
echo '"}}]}}}}'"#,
            megabytes << 20
        )
    };
    let result = r#"echo '{"type":"result","result":"done"}'"#;
    let fake = Fake::claude(&format!("cat >/dev/null; {}\n{}\n{result}", line(3), line(17)));
    let done = fake.run();
    assert_eq!(done.text(), "done");
    let What::ToolResult { output, .. } = &done.entries[1] else { panic!("{}", done.entries.len()) };
    assert_eq!(output.len(), (64 << 10) + "\n…".len());
    let note = "Skipped a line of output of more than 16 MB";
    assert_eq!(done.entries[2..], [What::Note { text: note.into() }]);
}

#[test]
fn what_cannot_start() {
    let mut fake = Fake::new();
    assert_eq!(fake.run().failure(), "claude: cannot run /not/there: No such file or directory (os error 2)");
    fake.request.cwd = fake.path("missing");
    let message = format!("claude: the directory {} does not exist", fake.path("missing").display());
    assert_eq!(fake.run().failure(), message);
    fake.request.backend = Some("nope".into());
    assert_eq!(fake.run().failure(), "unknown backend \"nope\" (available: claude)");
}

#[test]
fn a_panic_of_the_caller_leaves_nothing_running() {
    let fake = Fake::text("echo $$ > pid; echo ready; exec sleep 60");
    let run = std::panic::AssertUnwindSafe(|| {
        fake.run_with(&Cancel::new(), |event| {
            if matches!(event, Event::Entry(entry) if matches!(entry.what, What::Output { .. })) {
                panic!("expected by the test");
            }
        })
    });
    assert!(std::panic::catch_unwind(run).is_err());
    assert!(!alive(&fake.read("pid")));
}
