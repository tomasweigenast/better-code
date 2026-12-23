use bc_proto::{Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, run_with_input, run_with_open_pipe, stderr, stdout};

#[test]
fn lists_the_tasks_in_order() {
    let core = Core::new();
    let expected = "\
#  ID   SESSION    AGE  TASK
1  t12  any        3m   Task 12 [+]
2  t13  fix login  3m   Task 13 [+]
";
    for args in [&["queue"][..], &["queue", "ls"], &["queue", "-p", "shop"]] {
        assert_eq!(core.ok(args), expected);
    }
    for args in [&["queue", "--json"][..], &["queue", "ls", "--json"]] {
        let json: Value = serde_json::from_str(&core.ok(args)).unwrap();
        assert_eq!((json.as_array().unwrap().len(), &json[1]["id"]), (2, &json!(13)));
    }
    let empty = Core::answering(|request| match request {
        Request::Snapshot => Some(Reply::Snapshot(Default::default())),
        _ => None,
    });
    assert_eq!(empty.ok(&["queue"]), "no tasks\n");
}

#[test]
fn finds_the_project_as_the_core_does() {
    let core = Core::new();
    let run = |var: Option<(&str, &str)>, args: &[&str]| {
        assert!(bc(core.home.path(), args).envs(var).output().unwrap().status.success());
    };
    run(Some(("BC_SESSION", "k3f9")), &["queue"]);
    run(Some(("BC_AGENT_ID", "a1b2")), &["queue"]);
    assert_eq!(core.requests(), [] as [Value; 0], "the one of the session or agent");
    run(Some(("BC_SESSION", "k3f9")), &["queue", "--project", "blog"]);
    run(Some(("BC_SESSION", "gone")), &["queue"]);
    let projects: Vec<_> = core.requests().into_iter().map(|r| r["project"].clone()).collect();
    assert_eq!(projects, [json!("blog"), Value::Null]);
}

#[test]
fn adds_tasks() {
    let core = Core::new();
    assert_eq!(core.ok(&["queue", "add", "Fix", "it", "--session", "fix login"]), "t14\n");
    for args in [&["queue", "add", "-s", "k3"][..], &["queue", "add", "-s", "k3", "-"]] {
        let output = run_with_input(bc(core.home.path(), args), " one\ntwo\n".as_bytes());
        assert_eq!(stdout(&output), "t14\n", "{}", stderr(&output));
    }
    let add = |text| json!({"op": "add_task", "project": 1, "text": text, "session": "k3f9"});
    assert_eq!(core.requests(), [add("Fix it"), add("one\ntwo"), add("one\ntwo")]);
    core.ok(&["queue", "add", "x"]);
    assert_eq!(core.requests().pop().unwrap()["session"], Value::Null);
}

#[test]
fn changes_only_what_is_given() {
    let core = Core::new();
    core.ok(&["queue", "edit", "t13", "New", "text"]);
    core.ok(&["queue", "edit", "13", "--any"]);
    core.ok(&["queue", "edit", "t12", "--session", "k3f9"]);
    let output = run_with_input(bc(core.home.path(), &["queue", "edit", "t12"]), b"from the input\n");
    assert!(output.status.success(), "{}", stderr(&output));
    let update = |task, text, session: Value| json!({"op": "update_task", "task": task, "text": text, "session": session});
    let expected = [
        update(13, "New text", json!("k3f9")),
        update(13, "Task 13\nwith details", Value::Null),
        update(12, "Task 12\nwith details", json!("k3f9")),
        update(12, "from the input", Value::Null),
    ];
    assert_eq!(core.requests(), expected);
}

#[test]
fn moves_and_removes_tasks() {
    let core = Core::new();
    core.ok(&["queue", "move", "t13", "1"]);
    core.ok(&["queue", "rm", "t13", "12", "t13"]);
    let expected = [
        json!({"op": "move_task", "task": 13, "to": 0}),
        json!({"op": "remove_task", "task": 12}),
        json!({"op": "remove_task", "task": 13}),
    ];
    assert_eq!(core.requests(), expected);
}

#[test]
fn mistakes_change_nothing() {
    let core = Core::new();
    let none = "there is no task t9 in the queue; see `bcode queue ls`";
    for args in
        [&["queue", "rm", "t12", "t9"][..], &["queue", "move", "9", "1"], &["queue", "edit", "t9", "x"]]
    {
        assert_eq!(core.error(args), none);
    }
    assert!(core.error(&["queue", "add"]).contains("the task is empty"));
    assert!(core.error(&["queue", "edit", "t12", " "]).contains("bcode queue rm t12"));
    assert!(core.error(&["queue", "add", "x", "-s", "zz"]).contains("no session \"zz\""));
    let output = run_with_open_pipe(bc(core.home.path(), &["queue", "edit", "t12"]));
    assert!(stderr(&output).contains("what changes?"));
    assert_eq!(core.requests(), [] as [Value; 0]);
}
