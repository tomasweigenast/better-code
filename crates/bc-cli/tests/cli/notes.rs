use bc_proto::{Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, run_with_input, run_with_open_pipe, stderr, stdout};

#[test]
fn leaves_notes() {
    let core = Core::new();
    assert_eq!(core.ok(&["note", "add", "a.rs:3", "unwrap"]), "n14\n");
    core.ok(&["note", "add", "x", "--kind", "risk", "--body", "- one\n- two\n", "-p", "shop"]);
    let input = " the details\n".as_bytes();
    let output = run_with_input(bc(core.home.path(), &["note", "add", "y", "--body", "-"]), input);
    assert_eq!(stdout(&output), "n14\n", "{}", stderr(&output));
    core.ok(&["result", "ok", "all", "tests", "pass"]);
    core.ok(&["result", "fail", "2 tests fail"]);
    let notes: Vec<_> = core.requests().into_iter().map(|r| r["note"].clone()).collect();
    let note = |kind, title, body| json!({"kind": kind, "title": title, "body": body});
    let expected = [
        note("info", "a.rs:3 unwrap", ""),
        note("risk", "x", "- one\n- two"),
        note("info", "y", "the details"),
        note("result_ok", "all tests pass", ""),
        note("result_fail", "2 tests fail", ""),
    ];
    assert_eq!(notes, expected);
    assert_eq!(core.requests()[1]["origin"]["project"], "shop");
}

#[test]
fn the_input_is_only_read_if_asked() {
    let core = Core::new();
    let command = || bc(core.home.path(), &["note", "add", "x"]);
    assert_eq!(stdout(&run_with_open_pipe(command())), "n14\n");
    assert_eq!(stdout(&run_with_input(command(), b"")), "n14\n");
    let output = run_with_input(bc(core.home.path(), &["note", "add", "x", "--body", "-"]), b"");
    assert_eq!(stdout(&output), "n14\n");
    assert!(core.requests().iter().all(|r| r["note"]["body"] == ""));
}

#[test]
fn wrong_notes_are_not_left() {
    let core = Core::new();
    assert!(core.error(&["note", "add", " "]).contains("the note is empty"));
    assert!(core.error(&["note", "add", "a\nb"]).contains("several lines"));
    let error = core.error(&["result", "ok", &"ñ".repeat(301)]);
    assert!(error.contains("301 characters") && error.contains("--body"), "{error}");
    let output = run_with_input(bc(core.home.path(), &["note", "add", "x", "--body", "-"]), b"\xff");
    assert_eq!(stderr(&output), "bcode: the standard input is not UTF-8 text\n");
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn lists_notes() {
    let core = Core::new();
    let expected = "\
ID   KIND  FROM             AGE  TITLE
n12  risk  review (claude)  3m   a.rs:3 unwrap [+]
n13  ok    review (claude)  3m   a.rs:3 unwrap
";
    assert_eq!(core.ok(&["note", "ls"]), expected);
    assert_eq!(core.ok(&["note", "ls", "--kind", "nit"]), "no notes\n");
    for (kind, id) in [("risk", 12), ("result", 13)] {
        let json: Value = serde_json::from_str(&core.ok(&["note", "ls", "--kind", kind, "--json"])).unwrap();
        assert_eq!((json.as_array().unwrap().len(), &json[0]["id"]), (1, &json!(id)));
    }
}

#[test]
fn prints_a_note() {
    let core = Core::new();
    let expected = "n12 · risk · review (claude) · 3m ago\na.rs:3 unwrap\n\nIt can be empty.\nSee b.rs\n";
    assert_eq!(core.ok(&["note", "get", "n12"]), expected);
    assert_eq!(core.ok(&["note", "get", "13"]), "n13 · ok · review (claude) · 3m ago\na.rs:3 unwrap\n");
    assert_eq!(
        core.error(&["note", "get", "n9"]),
        "there is no note n9 in this project; see `bcode note ls`"
    );
}

#[test]
fn says_why_the_core_refuses() {
    let core = Core::answering(|request| match request {
        Request::Notes { .. } | Request::AddNote { .. } => Some(Reply::Error("not in any project".into())),
        _ => None,
    });
    assert_eq!(core.error(&["note", "ls"]), "not in any project");
    assert_eq!(core.error(&["note", "add", "x"]), "not in any project");
}

#[test]
fn dismisses_a_risk_with_a_reason() {
    let core = Core::new();
    let dismissed = "R1a2b3c dismissed: the next review and the user see why\n";
    assert_eq!(core.ok(&["note", "dismiss", "R1a2b3c", "--body", "a.rs:9 frees it"]), dismissed);
    let output =
        run_with_input(bc(core.home.path(), &["note", "dismiss", "R1a2b3c", "--body", "-"]), b"in a.rs:9\n");
    assert_eq!(stdout(&output), dismissed);
    let requests = core.requests();
    let sent: Vec<_> = requests.iter().map(|r| (&r["op"], &r["risk"], &r["reason"])).collect();
    let (op, risk) = (json!("dismiss_risk"), json!("R1a2b3c"));
    let (first, second) = (json!("a.rs:9 frees it"), json!("in a.rs:9\n"));
    assert_eq!(sent, [(&op, &risk, &first), (&op, &risk, &second)]);
}

#[test]
fn a_risk_is_not_dismissed_without_a_reason_or_by_its_note() {
    let core = Core::new();
    assert!(core.error(&["note", "dismiss", "R1a2b3c", "--body", " "]).contains("say why"));
    for args in [&["note", "dismiss", "R1a2b3c"][..], &["note", "dismiss", "n12", "--body", "no"]] {
        assert!(!bc(core.home.path(), args).output().unwrap().status.success(), "{args:?}");
    }
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn a_review_says_whether_a_criterion_is_met() {
    let core = Core::new();
    assert_eq!(core.ok(&["criterion", "2", "met", "the", "list", "is", "sorted"]), "criterion 2: met\n");
    assert_eq!(core.ok(&["criterion", "1", "unmet", "it returns 200"]), "criterion 1: not met\n");
    let sent: Vec<_> = core
        .requests()
        .into_iter()
        .map(|r| (r["number"].clone(), r["met"].clone(), r["basis"].clone()))
        .collect();
    assert_eq!(
        sent,
        [
            (json!(2), json!(true), json!("the list is sorted")),
            (json!(1), json!(false), json!("it returns 200"))
        ]
    );
}
