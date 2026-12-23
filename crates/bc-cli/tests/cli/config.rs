use bc_proto::{Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, run_with_input, stderr};

#[test]
fn shows_the_settings() {
    let core = Core::new();
    let shown = core.ok(&["config"]);
    assert_eq!(core.ok(&["config", "show", "-p", "shop"]), shown);
    for line in [
        "max-rounds        2 ",
        "auto-approve      off ",
        "messages          agent ",
        "read-guard        350 ",
        "review, then tests",
    ] {
        assert!(shown.contains(line), "{shown}");
    }
    for args in [&["config", "--json"][..], &["config", "show", "--json"]] {
        let json: Value = serde_json::from_str(&core.ok(args)).unwrap();
        assert_eq!((&json["max_rounds"], &json["checks"][0][0]["name"]), (&json!(2), &json!("review")));
    }
}

#[test]
fn changes_a_setting_and_sends_all_of_them() {
    let core = Core::new();
    assert!(
        core.ok(&["config", "set", "max-rounds", "3", "--project", "shop"]).contains("max-rounds        3 ")
    );
    let request = core.requests().pop().unwrap();
    assert_eq!((&request["op"], &request["project"]), (&json!("set_config"), &json!(1)));
    assert_eq!(request["origin"]["project"], "shop");
    let config = &request["config"];
    assert_eq!((&config["max_rounds"], &config["commit"]), (&json!(3), &json!(true)));
    assert_eq!(config["checks"].as_array().unwrap().len(), 2);
    let checks = r#"[[{"name": "lint", "kind": "custom", "prompt": "Run it"}]]"#;
    let output = run_with_input(bc(core.home.path(), &["config", "set", "checks", "-"]), checks.as_bytes());
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(core.requests().pop().unwrap()["config"]["checks"][0][0]["prompt"], "Run it");
}

#[test]
fn goes_back_to_the_defaults() {
    let core = Core::answering(|request| match request {
        Request::Snapshot => None,
        Request::Resolve { .. } => {
            let mut project = crate::fake::snapshot().projects.remove(0);
            (project.config.max_rounds, project.config.commit) = (7, false);
            Some(Reply::Resolved { project, folder: 1 })
        }
        _ => None,
    });
    core.ok(&["config", "reset", "commit"]);
    assert!(core.error(&["config", "reset"]).contains("--yes"));
    core.ok(&["config", "reset", "--yes"]);
    let sent: Vec<_> = core.requests().into_iter().filter(|r| r["op"] == "set_config").collect();
    let values = |r: &Value| (r["config"]["max_rounds"].clone(), r["config"]["commit"].clone());
    let sent: Vec<_> = sent.iter().map(values).collect();
    assert_eq!(sent, [(json!(7), json!(true)), (json!(2), json!(true))]);
}

#[test]
fn changes_the_checks() {
    let core = Core::new();
    let listed = "\
GROUP  NAME    KIND           AGENT       PROMPT
1      review  review         default
       lint    custom, edits  codex high  Run it [+]
2      tests   tests          default
";
    let add = ["config", "checks", "add", "lint", "--prompt", "Run it\nall", "--edits", "--with", "review"];
    assert_eq!(core.ok(&[&add[..], &["--backend", "codex", "--effort", "high"]].concat()), listed);
    core.ok(&["config", "checks", "edit", "review", "--model", "opus", "--rename", "look"]);
    core.ok(&["config", "checks", "edit", "tests", "--kind", "custom", "--prompt", "- x"]);
    core.ok(&["config", "checks", "move", "tests", "--before", "review"]);
    assert!(
        core.ok(&["config", "checks", "rm", "tests", "-p", "shop"]).ends_with("review  review  default\n")
    );
    let sent: Vec<_> = core.requests().into_iter().filter(|r| r["op"] == "set_config").collect();
    let step = |request: usize, group: usize| sent[request]["config"]["checks"][group][0].clone();
    assert_eq!((&step(1, 0)["name"], &step(1, 0)["choice"]["model"]), (&json!("look"), &json!("opus")));
    assert_eq!((&step(2, 1)["kind"], &step(2, 1)["prompt"]), (&json!("custom"), &json!("- x")));
    assert_eq!((&step(3, 0)["name"], &step(3, 1)["name"]), (&json!("tests"), &json!("review")));
    assert_eq!(sent[4]["config"]["checks"].as_array().unwrap().len(), 1);
    assert_eq!(core.ok(&["config", "checks"]), core.ok(&["config", "checks", "ls"]));
}

#[test]
fn says_why_a_setting_is_wrong() {
    let core = Core::answering(|request| match request {
        Request::SetConfig { .. } => Some(Reply::Error("two checks are called review".into())),
        _ => None,
    });
    assert_eq!(core.error(&["config", "checks", "add", "review"]), "two checks are called review");
    let sent = core.requests().len();
    assert_eq!(core.error(&["config", "set", "next", "maybe"]), "\"maybe\" is not on or off");
    assert!(core.error(&["config", "checks", "rm", "nope"]).contains("there is no check \"nope\""));
    assert!(core.requests()[sent..].iter().all(|r| r["op"] == "resolve"));
}
