use std::fs;

use bc_proto::{Hello, Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, home, run_with_input, stderr};

#[test]
fn ls_shows_running_sessions() {
    let core = Core::new();
    let expected = "\
ID    STATE  PROJECT   LABEL      AGE  TOOL
k3f9  idle   Shop/api  fix login  3m
";
    assert_eq!(core.ok(&["ls"]), expected);
    let all = core.ok(&["ls", "--all"]);
    assert!(all.contains("b2c4  ended (2)  Shop/web  shell"), "{all}");
    let json: Value = serde_json::from_str(&core.ok(&["ls", "--json"])).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 1);
    assert_eq!(json[0]["id"], "k3f9");
}

#[test]
fn run_starts_a_session_in_a_directory() {
    let core = Core::new();
    let dir = home();
    let path = dir.path().canonicalize().unwrap();
    // Relative, and without a terminal: prints the id and does not attach.
    let output = bc(core.home.path(), &["run", ".", "--name", "x", "--shell", "--", "ls", "-l"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "n3w1\n", "{}", stderr(&output));
    let requests = core.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0]["op"], "start_session");
    assert_eq!(requests[0]["place"], json!({"directory": path}));
    assert_eq!(requests[0]["kind"], "shell");
    assert_eq!(requests[0]["name"], "x");
    assert_eq!(requests[0]["args"], json!(["ls", "-l"]));
}

#[test]
fn run_in_a_given_project() {
    let resolved = |folder| Reply::Resolved {
        project: bc_proto::Project {
            id: 1,
            name: "Shop".into(),
            folders: vec![],
            config: Default::default(),
            created_at: 0,
        },
        folder,
    };
    // What the core says of the directory alone, and where the session starts.
    let place = |without_project: Reply| {
        let core = Core::answering(move |request| match request {
            Request::Resolve { project: Some(name), .. } if name == "shop" => Some(resolved(7)),
            Request::Resolve { project: None, .. } => Some(without_project.clone()),
            _ => None,
        });
        core.ok(&["run", "/tmp", "--project", "shop"]);
        core.requests().pop().unwrap()["place"].clone()
    };
    let tmp = std::path::Path::new("/tmp").canonicalize().unwrap();
    assert_eq!(place(resolved(7)), json!({"directory": tmp}));
    assert_eq!(place(resolved(8)), json!({"folder": 7}));
    assert_eq!(place(Reply::Error("in several".into())), json!({"folder": 7}));
}

#[test]
fn run_fails_with_the_reason() {
    let core = Core::answering(|request| match request {
        Request::StartSession(_) => Some(Reply::Error("/x is not in any project; create one".into())),
        _ => None,
    });
    assert_eq!(core.error(&["run", "/tmp"]), "/x is not in any project; create one");
    assert!(core.error(&["run", "/none/nope"]).starts_with("can't open /none/nope: "));
    // Never created without asking.
    assert!(core.requests().iter().all(|r| r["op"] == "start_session"));
}

#[test]
fn commands_on_a_session() {
    let core = Core::new();
    core.ok(&["send", "k3", "hola"]);
    core.ok(&["send", "fix login", "--no-enter", "--", "--x"]);
    core.ok(&["kill", "k3f9"]);
    core.ok(&["rename", "k3f9", "new name"]);
    core.ok(&["rename", "k3f9"]);
    core.ok(&["rm", "b2"]);
    assert_eq!(core.ok(&["read", "k3f9", "--history", "5"]), "line 1\nline 2\n");
    assert_eq!(core.ok(&["resume", "b2c4"]), "n3w1\n");
    let mut requests = core.requests();
    requests.last_mut().unwrap().as_object_mut().unwrap().remove("size");
    let expected = [
        json!({"op": "send", "session": "k3f9", "text": "hola", "submit": true}),
        json!({"op": "send", "session": "k3f9", "text": "--x", "submit": false}),
        json!({"op": "kill", "session": "k3f9"}),
        json!({"op": "rename_session", "session": "k3f9", "name": "new name"}),
        json!({"op": "rename_session", "session": "k3f9", "name": null}),
        json!({"op": "remove_session", "session": "b2c4"}),
        json!({"op": "read_screen", "session": "k3f9", "history": 5}),
        json!({"op": "resume", "session": "b2c4"}),
    ];
    assert_eq!(requests, expected);
    assert_eq!(core.error(&["kill", "zz"]), "there is no session \"zz\"; see `bcode ls --all`");
}

#[test]
fn send_reads_the_standard_input() {
    let core = Core::new();
    let output = run_with_input(bc(core.home.path(), &["send", "k3f9", "-"]), "uno\ndos\n".as_bytes());
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(core.requests()[0]["text"], "uno\ndos");
}

#[test]
fn projects() {
    let core = Core::new();
    let dir = home();
    fs::create_dir(dir.path().join("web")).unwrap();
    let path = dir.path().canonicalize().unwrap();
    let listed = "\
ID  PROJECT  FOLDER           PATH
1   Shop     api     primary  /none/api
             web              /none/web
";
    assert_eq!(core.ok(&["project", "ls"]), listed);
    let output = bc(core.home.path(), &["project", "new", "Blog", ".", "web"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), listed, "{}", stderr(&output));
    core.ok(&["project", "rename", "shop", "Store"]);
    core.ok(&["project", "add", "1", dir.path().to_str().unwrap(), "--alias", "docs"]);
    core.ok(&["project", "remove", "Shop", "WEB"]);
    core.ok(&["project", "primary", "Shop", "/none/web"]);
    core.ok(&["project", "rm", "Shop", "--yes"]);
    let folders = json!([{"path": path, "alias": null}, {"path": path.join("web"), "alias": null}]);
    let expected = [
        json!({"op": "create_project", "name": "Blog", "folders": folders}),
        json!({"op": "rename_project", "project": 1, "name": "Store"}),
        json!({"op": "add_folder", "project": 1, "folder": {"path": path, "alias": "docs"}}),
        json!({"op": "remove_folder", "folder": 2}),
        json!({"op": "update_folder", "folder": 2, "alias": null, "primary": true}),
        json!({"op": "delete_project", "project": 1}),
    ];
    assert_eq!(core.requests(), expected);
}

#[test]
fn project_mistakes_change_nothing() {
    let core = Core::new();
    assert!(core.error(&["project", "new", "x", "/none/nope"]).starts_with("can't open /none/nope"));
    assert!(core.error(&["project", "rm", "nope"]).contains("there is no project \"nope\""));
    assert!(core.error(&["project", "remove", "shop", "nope"]).contains("it has api, web"));
    assert_eq!(core.error(&["project", "rm", "shop"]), "pass --yes to forget project \"Shop\"");
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn core_status_and_stop() {
    let core = Core::answering(|request| match request {
        Request::Shutdown { force: false } => Some(Reply::Error("1 session is running".into())),
        _ => None,
    });
    let status = core.ok(&["core", "status"]);
    let expected = format!("pid       {}\n", std::process::id());
    assert!(status.starts_with(&expected) && status.contains("1 running, 1 ended"), "{status}");
    assert_eq!(
        core.error(&["core", "stop"]),
        "1 session is running; end them first, or stop it even so with --force"
    );
    core.ok(&["core", "stop", "--force"]);
    assert!(core.error(&["core", "status"]).contains("not running"));
    assert_eq!(core.ok(&["core", "stop"]), "the core is not running\n");
}

#[test]
fn a_core_with_another_protocol_can_be_stopped() {
    let hello = Hello { protocol: 99, version: "9.9.9".into(), pid: 1 };
    let core = Core::with(hello, |_| None, |_, _| {});
    let error = core.error(&["ls"]);
    assert!(error.contains("9.9.9") && error.contains("bcode core stop"), "{error}");
    let status = core.ok(&["core", "status"]);
    assert!(status.contains("9.9.9") && status.contains("bcode core stop"), "{status}");
    core.ok(&["core", "stop"]);
    assert_eq!(core.requests(), [json!({"op": "shutdown", "force": false})]);
}

#[test]
fn core_status_does_not_start_it() {
    let home = home();
    let output = bc(home.path(), &["core", "status"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("bcode: the better-code core is not running"));
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn attach_needs_a_terminal() {
    let core = Core::new();
    assert_eq!(core.error(&["attach", "k3f9"]), "attaching needs a terminal");
    assert_eq!(core.requests(), [] as [Value; 0]);
}

/// With the real core.
#[test]
fn starts_the_core_in_a_session_of_its_own() {
    let home = home();
    let run = |args: &[&str]| {
        let output = bc(home.path(), args).env("SHELL", "/bin/sh").output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(run(&["ls"]), "no running sessions\n");
    let status = run(&["core", "status"]);
    let pid: i32 = status.lines().next().unwrap().trim_start_matches("pid").trim().parse().unwrap();
    // Otherwise it would take the terminal from whoever started it.
    let session = unsafe { libc::getsid(pid) };
    run(&["core", "stop"]);
    assert_eq!(session, pid);
}
