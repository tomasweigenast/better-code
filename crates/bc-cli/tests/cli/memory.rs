use bc_proto::{Found, Memory, MemoryAction, ProjectMemory, Proposed, Reply, Request, Settings, Trust};
use serde_json::{Value, json};

use crate::fake::{Core, bc, memory, run_with_input, snapshot, stderr, stdout};

fn with_input(core: &Core, args: &[&str], input: &str) -> std::process::Output {
    let output = run_with_input(bc(core.home.path(), args), input.as_bytes());
    assert!(output.status.success(), "{args:?}: {}", stderr(&output));
    output
}

fn action(core: &Core) -> Value {
    core.requests().pop().unwrap()["action"].clone()
}

#[test]
fn searches_and_prints_what_they_say() {
    let core = Core::new();
    let found = core.ok(&["memory", "search", "what", "dates?", "--type", "convention", "-n", "3", "--text"]);
    assert_eq!(
        found,
        "m3 · convention · api/dates · review (codex) · 3m ago\nDates are UTC\nEverywhere.\nSee dates.rs\n"
    );
    let sent =
        json!({"do": "search", "query": "what dates?", "kind": "convention", "limit": 3, "text_only": true});
    assert_eq!(action(&core), sent);
    let json: Value = serde_json::from_str(&core.ok(&["memory", "search", "x", "--json"])).unwrap();
    assert_eq!((&json["memories"][0]["id"], &json["method"]), (&json!(3), &json!("text")));
}

#[test]
fn nothing_relevant_is_an_answer() {
    let core = Core::answering(|request| match request {
        Request::Memory { action: MemoryAction::Search { .. }, .. } => {
            Some(Reply::Found(Found { note: Some("it took too long".into()), ..Found::default() }))
        }
        _ => None,
    });
    let output = core.bc(&["memory", "search", "x"]);
    assert_eq!(stdout(&output), "nothing relevant\n");
    assert_eq!(stderr(&output), "no model looked at them: it took too long\n");
}

#[test]
fn a_long_memory_is_cut_only_in_a_search() {
    let long = |id| {
        let mut memory = memory(id);
        memory.draft.content = "ñ".repeat(2000);
        memory
    };
    let core = Core::answering(move |request| match request {
        Request::Memory { action: MemoryAction::Search { .. }, .. } => {
            Some(Reply::Found(Found { memories: vec![long(3)], ..Found::default() }))
        }
        Request::Memory { action: MemoryAction::Get { .. }, .. } => Some(Reply::Memory(long(3).into())),
        _ => None,
    });
    assert!(core.ok(&["memory", "search", "x"]).ends_with("ñ…\n(more in `bcode memory get m3`)\n"));
    assert!(core.ok(&["memory", "get", "m3"]).contains(&"ñ".repeat(2000)));
}

#[test]
fn prints_one_with_what_it_said_before() {
    let core = Core::new();
    let now = core.ok(&["memory", "get", "m3"]);
    assert!(now.contains("m3 · ") && !now.contains("revision"), "{now}");
    assert!(now.ends_with("See dates.rs\nKeywords: timezone zona horaria\n"), "{now}");
    let all = core.ok(&["memory", "get", "3", "--history"]);
    assert!(
        all.ends_with("--- revision 1 · you · 2h ago\nDates are local\n\nEverywhere.\nSee dates.rs\n"),
        "{all}"
    );
    assert!(!all.contains("revision 2"), "{all}");
}

#[test]
fn lists_them() {
    let listed = "\
ID  TYPE                AGE  TITLE
m3  convention  pinned  3m   Dates are UTC
m4  convention          3m   Dates are UTC
";
    assert_eq!(Core::new().ok(&["memory", "ls", "--type", "gotcha"]), listed);
}

#[test]
fn lists_only_the_doubtful_ones() {
    let core = Core::answering(|request| match request {
        Request::Memory { action: MemoryAction::List { .. }, .. } => {
            let with = |id, trust| Memory { trust, ..memory(id) };
            let stale = Trust { changed_files: vec!["api/dates.rs".into()], ..Trust::default() };
            let unused = Trust { unused: true, ..Trust::default() };
            Some(Reply::Memories(vec![memory(3), with(4, stale), with(5, unused)]))
        }
        _ => None,
    });
    let ids = |args: &[&str]| {
        let listed = core.ok(&[&["memory", "ls"], args].concat());
        listed.lines().skip(1).map(|line| line[..2].to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&[]), ["m3", "m4", "m5"]);
    assert_eq!(ids(&["--stale"]), ["m4"]);
    assert_eq!(ids(&["--unused"]), ["m5"]);
    assert_eq!(core.ok(&["memory", "ls", "--stale", "--unused"]), "no memories\n");
}

#[test]
fn saves_and_changes_them() {
    let core = Core::new();
    let add = [
        "memory",
        "add",
        "--type",
        "gotcha",
        "--title",
        "T",
        "--topic",
        "a/b",
        "--folder",
        "WEB",
        "--keywords",
        "k w",
        "--pin",
    ];
    assert_eq!(stdout(&with_input(&core, &add, " one\ntwo\n")), "m4\n");
    let draft = json!({"kind": "gotcha", "title": "T", "content": "one\ntwo", "topic": "a/b", "folder": 2, "keywords": "k w"});
    assert_eq!(action(&core), json!({"do": "add", "draft": draft, "pinned": true}));

    let output = with_input(&core, &["memory", "edit", "m3", "--topic", "", "--folder", ""], "");
    assert!(stderr(&output).contains("revision 2"));
    let edit =
        json!({"kind": null, "title": null, "content": null, "topic": "", "folder": 0, "keywords": null});
    assert_eq!(action(&core), json!({"do": "edit", "memory": 3, "edit": edit}));
    with_input(&core, &["memory", "edit", "m3", "--keywords", ""], "");
    assert_eq!(action(&core)["edit"]["keywords"], "");
    with_input(&core, &["memory", "edit", "m3"], "new\n");
    assert_eq!(action(&core)["edit"]["content"], "new");

    for (args, sent) in [
        (["memory", "pin", "m3"], json!({"do": "pin", "memory": 3, "pinned": true})),
        (["memory", "unpin", "3"], json!({"do": "pin", "memory": 3, "pinned": false})),
        (["memory", "confirm", "m3"], json!({"do": "confirm", "memory": 3})),
        (["memory", "rm", "m3"], json!({"do": "remove", "memory": 3})),
    ] {
        core.ok(&args);
        assert_eq!(action(&core), sent);
    }
}

#[test]
fn says_what_is_missing() {
    let core = Core::new();
    assert!(
        core.error(&["memory", "add", "--type", "fact", "--title", "T"]).contains("the content is missing")
    );
    assert!(core.error(&["memory", "edit", "m3"]).contains("nothing to change"));
    let error = core.error(&["memory", "edit", "m3", "--folder", "nope"]);
    assert_eq!(error, "\"Shop\" has no folder \"nope\": it has api, web");
    for args in [&["memory", "approve"][..], &["memory", "reject", "--all", "p1"], &["memory", "get", "x3"]] {
        assert_eq!(core.bc(args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn proposes() {
    let core = Core::new();
    let args = ["memory", "propose", "--type", "fact", "--title", "T"];
    let output = with_input(&core, &args, "why");
    assert_eq!(stdout(&output), "p7\n");
    assert!(stderr(&output).contains("the user decides"));

    let core = Core::answering(|request| match request {
        Request::Memory { .. } => Some(Reply::Proposed(Proposed::Known("it is already saved as m3".into()))),
        _ => None,
    });
    let output = with_input(&core, &args, "why");
    assert_eq!((stdout(&output), &*stderr(&output)), ("", "not needed: it is already saved as m3\n"));
}

#[test]
fn decides_about_proposals() {
    let core = Core::new();
    let pending = core.ok(&["memory", "pending"]);
    assert!(pending.starts_with("p7 · convention · api/dates · review (codex) · from the files · 3m ago\n"));
    assert!(pending.ends_with("It will change the one with its topic: m1 · Dates are UTC\n"), "{pending}");
    core.ok(&["memory", "approve", "p7", "8"]);
    assert_eq!(action(&core), json!({"do": "approve", "proposals": [7, 8], "replace": null}));
    core.ok(&["memory", "approve", "p7", "--replace", "m3"]);
    assert_eq!(action(&core), json!({"do": "approve", "proposals": [7], "replace": 3}));
    core.ok(&["memory", "approve", "--all"]);
    assert_eq!(action(&core), json!({"do": "approve", "proposals": [], "replace": null}));
    core.ok(&["memory", "reject", "p7", "--reason", "obvious"]);
    assert_eq!(action(&core), json!({"do": "reject", "proposals": [7], "reason": "obvious"}));
}

#[test]
fn turns_it_on_and_off() {
    let core = Core::new();
    let changes = |args: &[&str]| {
        core.ok(args);
        core.requests().pop().unwrap()["changes"].clone()
    };
    let on = json!({"memory": {"enabled": true, "extract": true, "model_search": true}});
    assert_eq!(changes(&["memory", "enable"]), on);
    let custom = changes(&["memory", "enable", "--no-extract", "--no-model-search", "--model", "sonnet"]);
    let other = json!({"enabled": true, "extract": false, "model_search": false, "model": "sonnet"});
    assert_eq!(custom, json!({ "memory": other }));
    assert_eq!(changes(&["memory", "disable"]), json!({"memory": {"enabled": false}}));
}

#[test]
fn tells_how_it_is() {
    assert!(Core::new().ok(&["memory", "status"]).contains("`bcode memory enable` turns it on"));
    let core = Core::answering(|request| match request {
        Request::Snapshot => {
            let mut settings = Settings::default();
            settings.memory.enabled = true;
            let memory = vec![ProjectMemory { project: 1, memories: 12, pending: 3, revision: 1 }];
            Some(Reply::Snapshot(bc_proto::Snapshot { settings, memory, ..snapshot() }))
        }
        _ => None,
    });
    let status = core.ok(&["memory", "status"]);
    assert!(status.starts_with("The memory is on, with claude haiku\n"), "{status}");
    assert!(
        status.ends_with("Shop: 12 saved, and 3 that wait for you: `bcode memory pending`\n"),
        "{status}"
    );
    let json: Value = serde_json::from_str(&core.ok(&["memory", "status", "--json"])).unwrap();
    assert_eq!((&json["settings"]["enabled"], &json["pending"]), (&json!(true), &json!(3)));
}

#[test]
fn scans_and_waits_for_it() {
    let core = Core::new();
    let output = core.bc(&["memory", "scan", "--focus", "the tests", "--model", "opus"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "All good.\n");
    let sent = core.requests().into_iter().find(|r| r["op"] == "memory").unwrap();
    assert_eq!(
        (&sent["action"]["focus"], &sent["action"]["choice"]["model"]),
        (&json!("the tests"), &json!("opus"))
    );
    assert_eq!(core.ok(&["memory", "scan", "--detach"]), "a1b2\n");
}

#[test]
fn an_empty_context_prints_nothing_and_the_log_says_what_happened() {
    let core = Core::new();
    assert_eq!(core.ok(&["memory", "context", "fix", "it"]), "");
    assert_eq!(action(&core), json!({"do": "context", "query": "fix it"}));
    let log = core.ok(&["memory", "log", "-n", "5"]);
    assert!(log.contains("recalled  you  dates  2 · model · $0.02 · 1.5s"), "{log}");
}

#[test]
fn writes_the_keywords_that_are_missing() {
    assert_eq!(Core::new().ok(&["memory", "keywords", "--fill", "--yes"]), "", "they all have some");
    let core = Core::answering(|request| match request {
        Request::Memory { action: MemoryAction::List { .. }, .. } => {
            let bare = |id| {
                let mut memory = memory(id);
                memory.draft.keywords.clear();
                memory
            };
            Some(Reply::Memories((1..=30).map(bare).chain([memory(31)]).collect()))
        }
        _ => None,
    });
    let listed = core.ok(&["memory", "keywords"]);
    assert!(listed.contains("m30 ") && !listed.contains("m31 "), "{listed}");
    // Nobody is there to say yes: nothing is spent.
    let error = core.error(&["memory", "keywords", "--fill"]);
    assert!(error.contains("--yes"), "{error}");
    let done = |core: &Core, what: &str| -> Vec<Value> {
        let actions = core.requests().into_iter().map(|request| request["action"].clone());
        actions.filter(|action| action["do"] == what).collect()
    };
    assert!(done(&core, "suggest_keywords").is_empty());
    let shown = core.ok(&["memory", "keywords", "--fill", "--yes"]);
    assert!(shown.contains("words of 30"), "{shown}");
    let asked: Vec<_> =
        done(&core, "suggest_keywords").iter().map(|a| a["memories"].as_array().unwrap().len()).collect();
    assert_eq!(asked, [25, 5], "a few at a time");
    let saved = done(&core, "fill_keywords");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["keywords"].as_array().unwrap().len(), 30);
}
