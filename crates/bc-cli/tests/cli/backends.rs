use bc_proto::{Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, run_with_input, run_with_open_pipe, stderr};

fn preset() -> &'static str {
    bc_agents::presets().into_keys().next().unwrap()
}

#[test]
fn lists_backends() {
    let core = Core::new();
    let expected = "\
NAME    MODELS                  EFFORTS
claude  sonnet (default), opus  low
";
    assert_eq!(core.ok(&["backends", "ls"]), expected);
    let json: Value = serde_json::from_str(&core.ok(&["backends", "ls", "--json"])).unwrap();
    assert_eq!(json[0]["name"], "claude");
}

#[test]
fn sets_backends() {
    let core = Core::new();
    core.ok(&["backends", "add", preset()]);
    core.ok(&["backends", "add", "mine", "--preset", preset()]);
    let output = run_with_open_pipe(bc(core.home.path(), &["backends", "add", preset()]));
    assert!(output.status.success(), "{}", stderr(&output));
    // A spec wins over the preset of the same name.
    let output =
        run_with_input(bc(core.home.path(), &["backends", "add", preset()]), b"{\"command\": \"x\"}");
    assert_eq!(stderr(&output), format!("backend {} set from its spec\n", preset()));
    core.ok(&["backends", "rm", "mine"]);
    let set = |name: &str, spec: Value| json!({"op": "set_backend", "name": name, "spec": spec});
    let expected = [
        set(preset(), json!(preset())),
        set("mine", json!(preset())),
        set(preset(), json!(preset())),
        set(preset(), json!({"command": "x"})),
        set("mine", Value::Null),
    ];
    assert_eq!(core.requests(), expected);
}

#[test]
fn wrong_backends_are_not_set() {
    let core = Core::new();
    for args in [&["backends", "add", "nope"][..], &["backends", "add", "x", "--preset", "nope"]] {
        let error = core.error(args);
        assert!(error.contains("no preset \"nope\"") && error.contains(preset()), "{error}");
    }
    for (input, message) in [(&b"{"[..], "not JSON"), (b"[]", "JSON object"), (b"\xff", "not UTF-8")] {
        let output = run_with_input(bc(core.home.path(), &["backends", "add", "x"]), input);
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
    }
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn says_why_the_core_refuses() {
    let core = Core::answering(|request| match request {
        Request::SetBackend { .. } => Some(Reply::Error("backend a: used by b".into())),
        _ => None,
    });
    assert_eq!(core.error(&["backends", "rm", "a"]), "backend a: used by b");
}
