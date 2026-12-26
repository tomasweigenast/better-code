use std::process::Output;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use bc_proto::{
    Before, Change, ChangedFile, Check, CheckState, DiffPart, Event, FileChange, Flow, Hello, LineCount,
    Reply, RepoChanges, Request, Snapshot, Stage, send,
};
use serde_json::{Value, json};

use crate::attach::Terminal;
use crate::fake::{Core, bc, flow, run_with_input, run_with_open_pipe, session, snapshot, stderr, stdout};

fn file(path: &str, before: Before) -> ChangedFile {
    let lines = Some(LineCount { added: 8, removed: 2 });
    ChangedFile { path: path.into(), change: FileChange::Modified, lines, before }
}

fn repo(name: &str) -> RepoChanges {
    RepoChanges {
        root: format!("/none/{name}").into(),
        name: name.into(),
        branch: Some("main".into()),
        message: format!("fix: {name}"),
        files: vec![file("notes.txt", Before::Yes), file("a.rs", Before::No)],
        more_files: 0,
        made: vec![],
        traces: vec![],
        commit: None,
    }
}

/// It waits for approval, with changes in two repositories.
fn approval(session: &str) -> Flow {
    Flow { repos: vec![repo("api"), repo("web")], ..flow(session, Stage::Approval) }
}

fn check(name: &str) -> Check {
    Check {
        name: name.into(),
        group: 0,
        agent: None,
        state: CheckState::Passed,
        summary: None,
        findings: vec![],
        unread: vec![],
        denied: vec![],
    }
}

/// The usual state, plus another session, "d4e5", and these flows.
fn state(flows: Vec<Flow>) -> Snapshot {
    let mut snapshot = snapshot();
    snapshot.sessions.push(session("d4e5"));
    Snapshot { flows, ..snapshot }
}

fn with(flows: Vec<Flow>) -> Core {
    Core::answering(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state(flows.clone()))),
        _ => None,
    })
}

/// The requests that change something.
fn decisions(core: &Core) -> Vec<Value> {
    core.requests().into_iter().filter(|r| r["op"] != "resolve").collect()
}

/// A core whose flow goes through these changes once it is approved.
fn approving(flow: Flow, changes: Vec<Change>) -> Core {
    let approved = Arc::new(AtomicBool::new(false));
    let (state, seen) = (state(vec![flow]), approved.clone());
    let answer = move |request: &Request| match request {
        Request::Snapshot | Request::Subscribe => Some(Reply::Snapshot(state.clone())),
        Request::Approve { .. } => {
            approved.store(true, Ordering::Relaxed);
            Some(Reply::Ok)
        }
        _ => None,
    };
    Core::with(Hello::new(), answer, move |request, mut stream| {
        if !matches!(request, Request::Subscribe) {
            return;
        }
        while !seen.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(5));
        }
        for (change, seq) in changes.iter().zip(2..) {
            let _ = send(&mut stream, &Event { seq, change: change.clone() });
        }
    })
}

fn changed(flow: Flow) -> Change {
    Change::Flow(flow.into())
}

/// With the first repositories already committed.
fn committed(stage: Stage, count: usize) -> Flow {
    let mut flow = Flow { stage, revision: 6, ..approval("k3f9") };
    flow.repos.iter_mut().take(count).for_each(|repo| repo.commit = Some("1a2b3c4d5e6f".into()));
    flow
}

#[test]
fn starts_the_only_session_or_the_one_that_asks() {
    let core = Core::new();
    let expected = "k3f9 (fix login): working, round 0/2, 3m\nTask: Fix the login\n";
    assert_eq!(core.ok(&["workflow", "start"]), expected);
    core.ok(&["wf", "start", "--task", "t12"]);
    core.ok(&["wf", "start", "--session", "k3", "--text", "- Do it"]);
    core.ok(&["wf", "start", "--checks"]);
    let start = |start: Value| json!({"op": "start_flow", "session": "k3f9", "start": start});
    let expected =
        [json!("next"), json!({"task": 12}), json!({"text": "- Do it"}), json!("checks")].map(start);
    assert_eq!(decisions(&core), expected);

    let core = with(vec![]);
    let error = core.error(&["wf", "start"]);
    assert_eq!(error, "which session? Give one with --session: k3f9 (fix login), d4e5 (claude)");
    let output = bc(core.home.path(), &["wf", "start"]).env("BC_SESSION", "d4e5").output().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(decisions(&core)[0]["session"], "d4e5");
}

#[test]
fn shows_how_the_tasks_go() {
    let core = with(vec![approval("k3f9"), flow("d4e5", Stage::Checking)]);
    let all = core.ok(&["wf", "status"]);
    assert!(all.starts_with("k3f9 (fix login): waiting for approval, round 0/2, 3m\n"), "{all}");
    assert!(all.contains("M +8 -2      notes.txt  (from before the task)") && all.contains("web on main"));
    let one = core.ok(&["wf", "status", "d4"]);
    assert_eq!(one, "d4e5 (claude): checking, round 0/2, 3m\nTask: Fix the login\n");
    assert!(all.ends_with(&format!("\n\n{one}")), "{all}");
    let json: Value = serde_json::from_str(&core.ok(&["wf", "status", "--json"])).unwrap();
    assert_eq!((json.as_array().unwrap().len(), &json[0]["repos"][0]["name"]), (2, &json!("api")));
    let quiet = Core::new();
    assert_eq!(quiet.ok(&["wf", "status"]), "no session has a task\n");
    let error = quiet.error(&["wf", "status", "k3f9"]);
    assert_eq!(error, "k3f9 (fix login) has no task; give it one with `bcode workflow start`");
}

#[test]
fn prints_the_changes_exactly() {
    let core = with(vec![approval("k3f9")]);
    assert_eq!(core.ok(&["wf", "diff"]), "# api\ndiff of /none/api\r\n# web\ndiff of /none/web\r\n");
    assert_eq!(core.ok(&["wf", "diff", "k3f9", "--repo", "web"]), "diff of /none/web\r\n");
    assert!(core.error(&["wf", "diff", "--repo", "x"]).ends_with("the ones with changes are api, web"));
}

#[test]
fn decides_about_the_only_session_that_waits() {
    let core = with(vec![flow("k3f9", Stage::Stopped), approval("d4e5")]);
    assert_eq!(core.ok(&["wf", "check"]), "checking k3f9 (fix login)\n");
    core.ok(&["wf", "skip", "k3f9"]);
    core.ok(&["wf", "reject", "use a map"]);
    core.ok(&["wf", "reject", "d4", "use", "a", "map"]);
    let output = run_with_input(bc(core.home.path(), &["wf", "reject", "-"]), b"one\ntwo\n");
    assert!(output.status.success(), "{}", stderr(&output));
    core.ok(&["wf", "stop", "k3f9"]);
    let mut sent = decisions(&core);
    for request in &mut sent {
        request.as_object_mut().unwrap().remove("origin");
    }
    let check = |how| json!({"op": "decide_checks", "flow": "k3f9", "revision": 5, "how": how});
    let reject = |text| json!({"op": "reject", "flow": "d4e5", "revision": 5, "feedback": text});
    let stop = json!({"op": "stop_flow", "flow": "k3f9"});
    let expected =
        [check("run"), check("skip"), reject("use a map"), reject("use a map"), reject("one\ntwo"), stop];
    assert_eq!(sent, expected);
}

#[test]
fn leaves_the_checks_of_what_changed_to_the_agent() {
    let core = with(vec![flow("k3f9", Stage::AskChecks), flow("d4e5", Stage::Stopped)]);
    assert_eq!(core.ok(&["wf", "check", "--agent"]), "k3f9 (fix login) decides whether the checks run\n");
    core.ok(&["wf", "check", "k3f9"]);
    core.ok(&["wf", "skip", "k3f9"]);
    let sent = decisions(&core);
    let how: Vec<_> = sent.iter().map(|request| request["how"].as_str().unwrap()).collect();
    assert_eq!(how, ["agent", "run", "skip"]);
    assert!(core.error(&["wf", "check", "--agent", "d4e5"]).contains("did not change after having finished"));
    assert!(core.ok(&["wf", "status", "k3f9"]).contains("bcode workflow check --agent"));
}

#[test]
fn a_session_says_what_happens_with_its_checks() {
    let core = with(vec![flow("k3f9", Stage::Checking)]);
    core.ok(&["checks", "run"]);
    core.ok(&["checks", "keep"]);
    assert!(core.ok(&["checks", "skip", "only", "a", "comment"]).contains("approval"));
    let sent = decisions(&core);
    let said: Vec<_> = sent.iter().map(|r| (r["op"].clone(), r["how"].clone(), r["why"].clone())).collect();
    let says = |how, why| (json!("session_checks"), json!(how), why);
    let expected =
        [says("run", json!(null)), says("keep", json!(null)), says("skip", json!("only a comment"))];
    assert_eq!(said, expected);
}

#[test]
fn runs_again_the_checks_that_could_not_run() {
    let mut broken = approval("d4e5");
    broken.checks = vec![Check { state: CheckState::Error, ..check("review") }];
    let core = with(vec![approval("k3f9"), broken]);
    assert_eq!(core.ok(&["wf", "check"]), "checking d4e5 (claude)\n");
    let sent = decisions(&core);
    assert_eq!((&sent[0]["op"], &sent[0]["how"]), (&json!("decide_checks"), &json!("run")));
    assert_eq!(
        core.error(&["wf", "check", "k3f9"]),
        "k3f9 (fix login) has no checks to run; it is waiting for approval"
    );
}

#[test]
fn does_not_guess_what_to_decide_about() {
    let core = with(vec![approval("k3f9"), approval("d4e5")]);
    let error = core.error(&["wf", "approve", "--yes"]);
    assert_eq!(error, "which session? More than one waits for approval: k3f9 (fix login), d4e5 (claude)");
    let error = core.error(&["wf", "check"]);
    let expected = "no session of \"Shop\" has checks to run; see `bcode workflow status`";
    assert_eq!(error, expected);
    let error = core.error(&["wf", "skip", "k3f9"]);
    assert_eq!(error, "k3f9 (fix login) is not stopped; it is waiting for approval");
    assert!(core.error(&["wf", "reject", "nope"]).contains("there is no session \"nope\""));
    assert_eq!(decisions(&core), [] as [Value; 0]);
}

#[test]
fn approves_and_says_what_was_committed() {
    let changes = vec![
        changed(committed(Stage::Committing, 0)),
        // Of another one.
        Change::FlowClosed("d4e5".into()),
        changed(committed(Stage::Committing, 2)),
        // The next task.
        changed(flow("k3f9", Stage::Working)),
    ];
    let core = approving(approval("k3f9"), changes);
    let out = core.ok(&["wf", "approve", "--yes"]);
    assert!(out.starts_with("api on main: 1 file\n") && out.contains("  Left out:\n"), "{out}");
    assert!(out.ends_with("\napi: 1a2b3c4 fix: api\nweb: 1a2b3c4 fix: web\n"), "{out}");
    let sent = &decisions(&core)[0];
    let commit = |name: &str| json!({"root": format!("/none/{name}"), "message": format!("fix: {name}"), "leave_out": ["notes.txt"]});
    assert_eq!((&sent["op"], &sent["revision"]), (&json!("approve"), &json!(5)));
    assert_eq!(sent["commits"], json!([commit("api"), commit("web")]));
}

#[test]
fn approves_only_a_part() {
    let core = approving(approval("k3f9"), vec![Change::FlowClosed("k3f9".into())]);
    let args = ["wf", "approve", "k3f9", "-y", "-m", "mine", "--repo", "web", "--include-before"];
    let out = core.ok(&[&args[..], &["--leave-out", "a.rs"]].concat());
    assert!(out.starts_with("api: nothing is committed\nweb on main: 1 file\n"), "{out}");
    assert!(out.ends_with("\napproved\n"), "{out}");
    let expected = json!([{"root": "/none/web", "message": "mine", "leave_out": ["a.rs"]}]);
    assert_eq!(decisions(&core)[0]["commits"], expected);
}

#[test]
fn says_why_a_commit_came_back() {
    let back = Flow { reason: Some("a hook refused it".into()), ..committed(Stage::Approval, 1) };
    let core = approving(approval("k3f9"), vec![changed(committed(Stage::Committing, 0)), changed(back)]);
    let output = core.bc(&["wf", "approve", "--yes"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).ends_with("\napi: 1a2b3c4 fix: api\n"), "{}", stdout(&output));
    assert!(stderr(&output).ends_with("bcode: not all was committed: a hook refused it\n"));
}

#[test]
fn a_core_that_goes_away_is_noticed() {
    let core = approving(approval("k3f9"), vec![]);
    let output = core.bc(&["wf", "approve", "--yes"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("lost the connection to the core before"), "{}", stderr(&output));
}

#[test]
fn nothing_is_approved_without_a_yes() {
    let core = with(vec![approval("k3f9")]);
    let output = core.bc(&["wf", "approve"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("fix: api"), "it shows what it would do");
    assert_eq!(stderr(&output), "bcode: pass --yes to approve this\n");
    assert_eq!(decisions(&core), [] as [Value; 0]);
}

#[test]
fn asks_before_committing() {
    for (answer, approved) in [("y\r", 1), ("\r", 0)] {
        let core = approving(approval("k3f9"), vec![Change::FlowClosed("k3f9".into())]);
        let mut terminal = Terminal::run(&core, &["wf", "approve"]);
        assert!(terminal.wait_for("Commit this? [y/N] ").contains("fix: web"));
        terminal.press(answer);
        assert_eq!(terminal.finish().0, 0);
        assert_eq!(decisions(&core).len(), approved);
    }
}

#[test]
fn a_project_may_not_commit() {
    let mut state = state(vec![approval("k3f9")]);
    state.projects[0].config.commit = false;
    let core = Core::answering(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state.clone())),
        _ => None,
    });
    let output = core.bc(&["wf", "approve"]);
    assert_eq!(stdout(&output), "api: nothing is committed\nweb: nothing is committed\n");
    assert!(core.error(&["wf", "approve", "-m", "x"]).contains("bcode config set commit on"));
}

#[test]
fn sessions_say_that_they_are_ready() {
    let core = Core::new();
    let run = |args: &[&str], input: &[u8]| -> Output {
        let mut command = bc(core.home.path(), args);
        command.env("BC_SESSION", "k3f9");
        run_with_input(command, input)
    };
    let output = run(&["ready", "It", "checks the token"], b"");
    assert!(stdout(&output).contains("end it now"), "{}", stderr(&output));
    run(&["ready", "- one\n- two"], b"");
    run(&["ready"], b"from the input\n");
    run(&["ready", "-"], b"from the input\n");
    let sent = core.requests();
    let summaries: Vec<_> = sent.iter().map(|r| r["summary"].clone()).collect();
    assert_eq!(summaries, ["It checks the token", "- one\n- two", "from the input", "from the input"]);
    assert_eq!((&sent[0]["op"], &sent[0]["origin"]["session"]), (&json!("ready"), &json!("k3f9")));
    let output = run_with_open_pipe(bc(core.home.path(), &["ready"]));
    assert!(stderr(&output).contains("what did you do?"));
}

#[test]
fn ready_sends_the_review_and_refuses_one_that_is_too_long() {
    let core = Core::new();
    let run = |args: &[&str], input: &[u8]| -> Output {
        let mut command = bc(core.home.path(), args);
        command.env("BC_SESSION", "k3f9");
        run_with_input(command, input)
    };
    let output = run(&["ready", "--review", "- one\n- two", "It checks"], b"");
    assert!(stdout(&output).contains("end it now"), "{}", stderr(&output));
    let long = "x".repeat(601);
    let output = run(&["ready", "--review", &long, "It checks"], b"");
    assert!(!output.status.success());
    assert!(stderr(&output).contains("the most is 600"), "{}", stderr(&output));
    let output = run(&["ready", "It checks", "--review", "- one"], b"");
    assert!(!output.status.success());
    assert!(stderr(&output).contains("before the summary"), "{}", stderr(&output));
    run(&["ready", "--review", "-", "It checks"], b"from the input\n");
    let sent = core.requests();
    let reviews: Vec<_> = sent.iter().map(|r| r["review"].clone()).collect();
    assert_eq!(reviews, [json!("- one\n- two"), json!("from the input")]);
}

#[test]
fn agents_propose_messages() {
    let core = Core::new();
    let mut command = bc(core.home.path(), &["propose", "--repo", "api", "-"]);
    command.env("BC_AGENT_ID", "a1b2");
    let output = run_with_input(command, b"fix: x\n\n- y\n");
    assert!(stdout(&output).starts_with("Noted. Don't commit"), "{}", stderr(&output));
    core.ok(&["propose", "fix:", "x"]);
    let sent = core.requests();
    assert_eq!((&sent[0]["repo"], &sent[0]["message"]), (&json!("api"), &json!("fix: x\n\n- y")));
    assert_eq!(sent[0]["origin"]["agent"], "a1b2");
    assert_eq!((&sent[1]["repo"], &sent[1]["message"]), (&Value::Null, &json!("fix: x")));
    assert_eq!(core.error(&["propose", " "]), "the commit message is empty");
}

#[test]
fn sessions_are_told_which_messages_are_missing() {
    let core = Core::answering(|request| match request {
        Request::Ready { .. } => {
            let missing = vec!["api".into(), "my web".into()];
            Some(Reply::Ready { flow: flow("k3f9", Stage::Working).into(), missing })
        }
        _ => None,
    });
    let told = core.ok(&["ready", "done"]);
    assert!(told.contains("  bcode propose --repo api \"<message>\"\n"), "{told}");
    assert!(told.contains("  bcode propose --repo 'my web' \"<message>\"\n"), "{told}");
}

#[test]
fn lists_what_changed() {
    let answer = |many, repos: Vec<RepoChanges>, problem: Option<&str>| {
        let problem = problem.map(str::to_owned);
        Core::answering(move |request| match request {
            Request::Changes { .. } => {
                Some(Reply::Changes { many, repos: repos.clone(), problem: problem.clone() })
            }
            _ => None,
        })
    };
    let mut api = repo("api");
    api.files.push(file("Cargo.lock", Before::No));
    api.made = vec!["wip".into()];
    let core = answer(true, vec![api, repo("web")], Some("docs: git failed"));
    let expected = "\
3 files changed. See their changes with `bcode diff <file>...`, several at once if they are short.
  M +8 -2      api/a.rs
  M +8 -2      api/Cargo.lock  (generated)
  M +8 -2      web/a.rs

From before the task, not part of it:
  M +8 -2      api/notes.txt
  M +8 -2      web/notes.txt

Already committed in api since the task started:
  wip

Could not look at everything: docs: git failed
";
    assert_eq!(core.ok(&["diff"]), expected);
    let core = answer(false, vec![repo("api")], None);
    assert!(core.ok(&["diff"]).contains("1 file changed") && core.ok(&["diff"]).contains(" a.rs\n"));
    assert_eq!(answer(false, vec![], None).ok(&["diff"]), "nothing changed\n");

    // As long as an agent can read.
    let mut long = repo("api");
    long.files = (0..1000).map(|n| file(&format!("src/some/long/folder/{n}.rs"), Before::No)).collect();
    let core = answer(false, vec![long], None);
    let first = core.ok(&["diff"]);
    assert!(
        first.len() < 25_000 && first.ends_with("\nThe list goes on: `bcode diff --part 2`\n"),
        "{first}"
    );
    let last = core.ok(&["diff", "--part", "3"]);
    assert!(last.contains("/999.rs\n") && !last.contains("goes on"), "{last}");
    assert_eq!(core.error(&["diff", "--part", "9"]), "the list has 3 parts");
}

#[test]
fn shows_the_changes_of_files_in_parts() {
    let core = Core::answering(|request| match request {
        Request::ReadChanges { files, part, .. } => {
            let part = part.unwrap_or(1);
            let text = format!("@@ -1 +1 @@\n+{part}\n");
            Some(Reply::Diff(vec![DiffPart { file: files[0].clone(), text, part, parts: 2 }]))
        }
        _ => None,
    });
    let expected = "\
# api/a.rs, part 1 of 2
@@ -1 +1 @@
+1

It goes on: `bcode diff api/a.rs --part 2`
These did not fit: `bcode diff 'my b.rs' c.rs`
";
    assert_eq!(core.ok(&["diff", "api/a.rs", "my b.rs", "c.rs"]), expected);
    let last = core.ok(&["diff", "a.rs", "--part", "2"]);
    assert_eq!(last, "# a.rs, part 2 of 2\n@@ -1 +1 @@\n+2\n");
}
