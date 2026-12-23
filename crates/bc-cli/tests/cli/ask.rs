use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::{Hello, Reply, Request};
use serde_json::{Value, json};

use crate::fake::{Core, bc, home, run_with_input, run_with_open_pipe, run_without_reader, stderr, stdout};

const ANSWER: &str = "Answer: Postgres (the recommended one)\n";
const GO_ON: &str = "No answer yet. Don't ask again; go on waiting with: bcode ask --wait q12\n";

fn ask_in(dir: &Path, core: &Core, args: &[&str]) -> Command {
    let mut command = bc(core.home.path(), args);
    command.current_dir(dir).env("BC_SESSION", "k3f9");
    command
}

#[track_caller]
fn assert_no_answer(output: &Output) {
    assert_eq!((output.status.code(), stdout(output)), (Some(3), GO_ON), "{}", stderr(output));
}

#[test]
fn asks_and_prints_only_the_answer() {
    let core = Core::new();
    let dir = home();
    let args = ["ask", "Which", "database?", "-o", "Postgres", "-o", "SQLite", "--recommended", "Postgres"];
    let output = ask_in(dir.path(), &core, &args).env("BC_AGENT_ID", "a1b2").output().unwrap();
    assert!(output.status.success());
    assert_eq!(stdout(&output), ANSWER);
    assert_eq!(stderr(&output), "question q12 asked; waiting for the user\n");
    let directory: PathBuf = dir.path().canonicalize().unwrap();
    let origin = json!({"session": "k3f9", "agent": "a1b2", "directory": directory, "project": null});
    let choices = json!({"options": ["Postgres", "SQLite"], "recommended": 0, "many": false});
    let requests = core.requests();
    assert_eq!(
        requests[0],
        json!({"op": "ask", "origin": origin, "text": "Which database?", "choices": choices, "risks": null})
    );
    assert_eq!((&requests[1]["op"], &requests[1]["question"]), (&json!("wait_answer"), &json!(12)));
    let millis = requests[1]["millis"].as_u64().unwrap();
    assert!((530_000..=540_000).contains(&millis), "{millis}");
}

#[test]
fn asks_with_several_answers_and_for_a_project() {
    let core = Core::new();
    core.ok(&["ask", "x", "--multi", "-o", "a", "-o", "b", "--recommended", "2", "--project", "shop"]);
    let asked = &core.requests()[0];
    assert_eq!(asked["choices"], json!({"options": ["a", "b"], "recommended": 1, "many": true}));
    assert_eq!(asked["origin"]["project"], "shop");
    assert_eq!(asked["origin"]["session"], Value::Null);
}

#[test]
fn wrong_questions_are_not_asked() {
    let core = Core::new();
    assert!(core.error(&["ask"]).starts_with("what is the question?"));
    assert_eq!(core.error(&["ask", " "]), "the question is empty");
    assert!(core.error(&["ask", "x", "--single"]).contains("at least two"));
    assert!(core.error(&["ask", "x", "-o", "a", "-o", "b"]).contains("--recommended"));
    let error = core.error(&["ask", "x", "-o", "a", "-o", "b", "--recommended", "3"]);
    assert!(error.contains("\"3\" is not an option"), "{error}");
    let output = run_with_input(bc(core.home.path(), &["ask", "-"]), b"a\xff");
    assert_eq!(stderr(&output), "bcode: the standard input is not UTF-8 text\n");
    assert_eq!(core.requests(), [] as [Value; 0]);
}

#[test]
fn reads_a_long_question_from_the_standard_input() {
    let core = Core::new();
    for args in [&["ask"][..], &["ask", "-"]] {
        let output = run_with_input(bc(core.home.path(), args), "¿Uno\no dos?\n".as_bytes());
        assert_eq!(stdout(&output), ANSWER, "{}", stderr(&output));
    }
    for asked in core.requests().iter().filter(|r| r["op"] == "ask") {
        assert_eq!(asked["text"], "¿Uno\no dos?");
    }
}

#[test]
fn an_input_that_never_ends_does_not_block() {
    let core = Core::new();
    let output = run_with_open_pipe(bc(core.home.path(), &["ask", "x"]));
    assert_eq!(stdout(&output), ANSWER);
    let output = run_with_open_pipe(bc(core.home.path(), &["ask"]));
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("bcode: what is the question?"));
}

#[test]
fn says_how_to_go_on_without_an_answer() {
    let core = Core::answering(|request| match request {
        Request::WaitAnswer { millis, .. } => {
            thread::sleep(Duration::from_millis(*millis));
            Some(Reply::Answer(None))
        }
        _ => None,
    });
    let started = Instant::now();
    assert_no_answer(&core.bc(&["ask", "x", "--timeout", "1s"]));
    assert!((Duration::from_secs(1)..Duration::from_secs(4)).contains(&started.elapsed()));
    assert_no_answer(&core.bc(&["ask", "--wait", "q12", "--timeout", "0s"]));
    assert_eq!(core.requests().iter().filter(|r| r["op"] == "ask").count(), 1);
}

#[test]
fn goes_on_waiting_for_a_question() {
    // The core may give up before the time is over.
    let times = AtomicUsize::new(0);
    let core = Core::answering(move |request| match request {
        Request::WaitAnswer { .. } if times.fetch_add(1, Ordering::Relaxed) < 3 => Some(Reply::Answer(None)),
        _ => None,
    });
    for id in ["q12", "12"] {
        assert_eq!(core.ok(&["ask", "--wait", id]), ANSWER);
    }
    let requests = core.requests();
    assert_eq!(requests.len(), 5);
    assert!(requests.iter().all(|r| r["op"] == "wait_answer" && r["question"] == 12));
}

#[test]
fn a_dismissed_question_is_an_error() {
    let core = Core::answering(|request| match request {
        Request::WaitAnswer { .. } => Some(Reply::Error("the user dismissed q12; decide yourself".into())),
        _ => None,
    });
    assert_eq!(core.error(&["ask", "--wait", "q12"]), "the user dismissed q12; decide yourself");
    assert_eq!(core.requests().len(), 1);
}

/// A core that goes away when somebody waits, and is not there afterwards.
fn leaving() -> Core {
    let home = home();
    let socket = home.path().join("core.sock");
    let answer = move |request: &Request| match request {
        Request::WaitAnswer { .. } => {
            std::fs::remove_file(&socket).unwrap();
            panic!("expected: the core goes away");
        }
        _ => None,
    };
    Core::at(home, Hello::new(), answer, |_, _| {})
}

#[test]
fn waits_for_a_core_that_restarts() {
    let old = leaving();
    let command = bc(old.home.path(), &["ask", "x"]);
    let waiting = thread::spawn(move || { command }.output().unwrap());
    while old.requests().len() < 2 {
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(200));
    let new = Core::at(old.home, Hello::new(), |_| None, |_, _| {});
    let output = waiting.join().unwrap();
    assert_eq!(stdout(&output), ANSWER, "{}", stderr(&output));
    assert!(stderr(&output).contains("lost the connection"));
    let requests = new.requests();
    assert_eq!(requests.len(), 1, "it does not ask again: {requests:?}");
    assert_eq!((&requests[0]["op"], &requests[0]["question"]), (&json!("wait_answer"), &json!(12)));
}

/// With the real core, which refuses to wait while it stops.
#[test]
fn a_question_outlives_the_core() {
    let home = home();
    let run = |args: &[&str]| {
        let output = bc(home.path(), args).env("SHELL", "/bin/sh").output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    };
    let dir = home.path().to_str().unwrap();
    run(&["project", "new", "x", dir]);
    let mut command = bc(home.path(), &["ask", "Why?", "--timeout", "30s"]);
    command.current_dir(home.path());
    let waiting = thread::spawn(move || command.output().unwrap());
    while run(&["questions"]) == "no questions\n" {
        thread::sleep(Duration::from_millis(20));
    }
    run(&["core", "stop"]);
    run(&["answer", "q1", "Because"]);
    let output = waiting.join().unwrap();
    run(&["core", "stop"]);
    assert_eq!(stdout(&output), "Because\n", "{}", stderr(&output));
    assert!(stderr(&output).contains("lost the connection"), "{}", stderr(&output));
}

#[test]
fn a_core_that_does_not_come_back_is_not_started() {
    let core = leaving();
    assert_no_answer(&core.bc(&["ask", "x", "--timeout", "1s"]));
    assert!(!core.home.path().join("core.sock").exists());
}

#[test]
fn a_reader_that_left_is_fine() {
    let core = Core::new();
    for args in [&["ask", "x"][..], &["questions"]] {
        let output = run_without_reader(bc(core.home.path(), args));
        assert!(output.status.success(), "{}", stderr(&output));
    }
}

#[test]
fn answers_questions() {
    let core = Core::new();
    core.ok(&["answer", "q12", "2"]);
    core.ok(&["answer", "12", "Oracle", "please"]);
    let output = run_with_input(bc(core.home.path(), &["answer", "q13", "-"]), b"2\n");
    assert!(output.status.success(), "{}", stderr(&output));
    core.ok(&["dismiss", "q12"]);
    let answer = |question, selected: Value, other, text| {
        let answer = json!({"selected": selected, "other": other, "notes": {}, "text": text});
        json!({"op": "answer", "question": question, "answer": answer})
    };
    let expected = [
        answer(12, json!([1]), "", ""),
        answer(12, json!([]), "Oracle please", ""),
        answer(13, json!([]), "", "2"),
        json!({"op": "dismiss_question", "question": 12}),
    ];
    assert_eq!(core.requests(), expected);
    for args in [&["answer", "q9", "x"][..], &["dismiss", "q9"]] {
        assert_eq!(core.error(args), "no question q9 waits for an answer; see `bcode questions`");
    }
}

#[test]
fn lists_questions() {
    let core = Core::new();
    let expected = "\
ID   PROJECT  FROM         AGE  QUESTION
q12  Shop     fix login    3m   Which database?
                                  1. Postgres (recommended)
                                  2. SQLite
q13  Shop     review a1b2  3m   Why?
                                Tell me
";
    assert_eq!(core.ok(&["questions"]), expected);
    let json: Value = serde_json::from_str(&core.ok(&["questions", "--json"])).unwrap();
    assert_eq!((json.as_array().unwrap().len(), &json[0]["id"]), (2, &json!(12)));
    let quiet = Core::answering(|request| match request {
        Request::Snapshot => Some(Reply::Snapshot(Default::default())),
        _ => None,
    });
    assert_eq!(quiet.ok(&["questions"]), "no questions\n");
}
