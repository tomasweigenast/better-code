use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::json;

use crate::harness::{Client, Core, WAIT};

const HOUR: u64 = 3600 * 1000;

fn from(core: &Core) -> Origin {
    Origin { directory: core.path("api"), ..Origin::default() }
}

fn from_session(id: &str) -> Origin {
    // Wherever it is: its project is known.
    Origin { session: Some(id.into()), directory: "/".into(), ..Origin::default() }
}

fn ask(origin: Origin, text: &str, options: &[&str]) -> Request {
    let options: Vec<_> = options.iter().map(|o| o.to_string()).collect();
    let choices = (!options.is_empty()).then_some(Choices { options, recommended: 0, many: false });
    Request::Ask { origin, text: text.into(), choices, risks: None }
}

fn wait(question: QuestionId, millis: u64) -> Request {
    Request::WaitAnswer { question, millis }
}

fn shell(c: &mut Client, core: &Core) -> String {
    c.start(Place::Directory(core.path("web")), SessionKind::Shell, &["cat"]).id
}

#[track_caller]
fn answered(reply: Reply) -> Option<String> {
    match reply {
        Reply::Answer(answer) => answer,
        other => panic!("{other:?}"),
    }
}

#[test]
fn everybody_who_waits_gets_the_answer() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let q = c.question(ask(from(&core), " Which color? ", &["Red", "Green"]));
    assert_eq!(
        (q.text.as_str(), q.project, &q.session, &q.agent),
        ("Which color?", project.id, &None, &None)
    );
    assert_eq!(c.snapshot().questions, std::slice::from_ref(&q));
    let waiters: Vec<_> = (0..5)
        .map(|_| {
            let mut client = core.connect();
            thread::spawn(move || client.ask(wait(q.id, HOUR)))
        })
        .collect();
    assert_eq!(answered(c.ask(wait(q.id, 20))), None);
    // A wrong answer leaves it as it was.
    let error = c.error(Request::Answer { question: q.id, answer: Answer::option(2) });
    assert_eq!(error, "There is no option 3");
    assert_eq!(c.snapshot().questions.len(), 1);
    c.ok(Request::Answer { question: q.id, answer: Answer::option(1) });
    for waiter in waiters {
        assert_eq!(answered(waiter.join().unwrap()).as_deref(), Some("Answer: Green"));
    }
    assert_eq!(c.snapshot().questions, []);
    let error = c.error(Request::Answer { question: q.id, answer: Answer::option(0) });
    assert!(error.contains("q1 was already answered"), "{error}");
    // Whoever comes late, even to the next core.
    assert_eq!(answered(c.ask(wait(q.id, 0))).as_deref(), Some("Answer: Green"));
    drop(c);
    core.restart();
    assert_eq!(answered(core.connect().ask(wait(q.id, 0))).as_deref(), Some("Answer: Green"));
}

#[test]
fn a_question_that_nobody_will_answer() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let q = c.question(ask(from(&core), "Why?", &[]));
    let mut waiting = core.connect();
    send(&mut waiting.0, &wait(q.id, u64::MAX)).unwrap();
    c.ok(Request::DismissQuestion { question: q.id });
    let reply: Reply = receive(&mut waiting.0).unwrap().unwrap();
    assert!(matches!(&reply, Reply::Error(e) if e.contains("was dismissed")), "{reply:?}");
    assert!(c.error(Request::DismissQuestion { question: q.id }).contains("was dismissed"));
    assert!(c.error(wait(99, 0)).contains("there is no question q99"));
    assert!(c.error(ask(from(&core), "  ", &[])).contains("empty"));
    assert!(c.error(ask(from(&core), "Which?", &["one"])).contains("at least two"));
    let outside = Origin { directory: core.path("bin"), ..Origin::default() };
    assert!(c.error(ask(outside, "Why?", &[])).contains("not in any project"));
    let named = Origin { directory: core.path("bin"), project: Some("tienda".into()), ..Origin::default() };
    c.question(ask(named, "Why?", &[]));
}

#[test]
fn a_named_project_wins_over_the_one_of_the_session() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let other = NewFolder { path: core.path("bin"), alias: None };
    c.ask(Request::CreateProject { name: "otro".into(), folders: vec![other] });
    let session = c.start(Place::Directory(core.path("api")), SessionKind::Shell, &["cat"]);
    let origin = Origin { session: Some(session.id), directory: core.path("api"), ..Origin::default() };
    let own = c.question(ask(origin.clone(), "Why?", &[]));
    assert_eq!(own.project, session.project);
    let named = c.question(ask(Origin { project: Some("otro".into()), ..origin }, "Why?", &[]));
    assert_ne!(named.project, session.project);
}

#[test]
fn a_connection_goes_on_after_waiting() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let q = c.question(ask(from(&core), "Why?", &[]));
    // The next request comes while the first one waits.
    send(&mut c.0, &wait(q.id, 100)).unwrap();
    send(&mut c.0, &Request::Answer { question: q.id, answer: Answer::text("Because") }).unwrap();
    assert_eq!(answered(receive(&mut c.0).unwrap().unwrap()), None);
    assert!(matches!(receive(&mut c.0).unwrap(), Some(Reply::Ok)));
    assert_eq!(answered(c.ask(wait(q.id, HOUR))).as_deref(), Some("Because"));
    assert!(matches!(c.ask(Request::Subscribe), Reply::Snapshot(_)));
}

#[test]
fn a_client_that_left_does_not_keep_the_core_waiting() {
    let mut core = Core::new();
    core.project();
    core.stop();
    core.start(Duration::from_millis(200));
    let mut c = core.connect();
    let q = c.question(ask(from(&core), "Why?", &[]));
    let mut waiting = core.connect();
    send(&mut waiting.0, &wait(q.id, HOUR)).unwrap();
    drop(c);
    drop(waiting);
    let start = Instant::now();
    core.join();
    assert!(start.elapsed() < WAIT);
    // Its question is still there.
    core.start(Duration::from_secs(3600));
    assert_eq!(core.connect().snapshot().questions, [q]);
}

#[test]
fn questions_end_with_their_session() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let (one, other) = (shell(&mut c, &core), shell(&mut c, &core));
    let claude = c.start(Place::Directory(core.path("api")), SessionKind::Claude, &[]).id;
    let first = c.question(ask(from_session(&one), "One?", &[]));
    assert_eq!((first.project, first.session.as_ref()), (project.id, Some(&one)));
    let second = c.question(ask(from_session(&other), "Other?", &[]));
    let third = c.question(ask(from_session(&claude), "Claude?", &[]));
    c.ok(Request::Kill { session: one.clone() });
    assert!(c.error(wait(first.id, HOUR)).contains("was dismissed"));
    let ids = |s: Snapshot| s.questions.iter().map(|q| q.id).collect::<Vec<_>>();
    assert_eq!(ids(c.snapshot()), [second.id, third.id]);
    // Something that outlives its session: it can ask, as itself.
    let late = c.question(ask(from_session(&one), "Late?", &[]));
    assert_eq!((late.project, &late.session), (project.id, &None));

    // Claude is back after a restart, and may wait again. The shell is not.
    let mut waiting = core.connect();
    send(&mut waiting.0, &wait(third.id, HOUR)).unwrap();
    drop(c);
    core.restart();
    let mut c = core.connect();
    assert_eq!(ids(c.snapshot()), [third.id, late.id]);
    assert!(c.error(wait(second.id, 0)).contains("was dismissed"));
    c.ok(Request::Answer { question: third.id, answer: Answer::text("Yes") });
    assert_eq!(answered(c.ask(wait(third.id, HOUR))).as_deref(), Some("Yes"));
}

#[test]
fn notes_of_a_project() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    let session = shell(&mut c, &core);
    c.ok(Request::RenameSession { session: session.clone(), name: Some("fixes".into()) });
    let add = |origin: Origin, title: &str, body: &str| Request::AddNote {
        origin,
        note: NewNote { kind: NoteKind::Risk, title: title.into(), body: body.into() },
    };
    let notes = |reply| match reply {
        Reply::Notes(notes) => notes,
        other => panic!("{other:?}"),
    };
    let first = notes(c.ask(add(from_session(&session), " a.rs:3 may fail ", "because\n\n")));
    let [note] = first.as_slice() else { panic!("{first:?}") };
    assert_eq!((note.title.as_str(), note.body.as_str()), ("a.rs:3 may fail", "because"));
    assert_eq!((note.author.as_str(), note.kind, note.project), ("fixes", NoteKind::Risk, project.id));
    let second = notes(c.ask(add(from(&core), &"ñ".repeat(NOTE_TITLE_MAX), "")));
    assert_eq!((second[0].author.as_str(), &second[0].session), ("user", &None));
    for (title, error) in
        [(" ", "needs a title"), ("a\nb", "single line"), (&"x".repeat(NOTE_TITLE_MAX + 1), "at most 300")]
    {
        let message = c.error(add(from(&core), title, ""));
        assert!(message.contains(error), "{message}");
    }

    // They outlive the session.
    c.ok(Request::Kill { session: session.clone() });
    c.wait_session(&session, |s| !s.running());
    c.ok(Request::RemoveSession { session });
    let all = notes(c.ask(Request::Notes { origin: from(&core) }));
    assert_eq!(all, [Note { session: None, ..note.clone() }, second[0].clone()]);
    drop(c);
    core.stop();
    let store = bc_store::Store::open(&core.path("bc.db")).unwrap();
    let log = store.events(Some(project.id), None, 100).unwrap();
    let logged: Vec<_> = log.iter().filter(|e| e.kind == "note").map(|e| e.data["author"].clone()).collect();
    assert_eq!(logged, [json!("user"), json!("fixes")]);
    // Only the last ones are listed.
    for i in 0..510 {
        store.add_note(Note { title: i.to_string(), ..second[0].clone() }).unwrap();
    }
    drop(store);
    core.start(Duration::from_secs(3600));
    let all = notes(core.connect().ask(Request::Notes { origin: from(&core) }));
    assert_eq!((all.len(), all[0].title.as_str(), all[499].title.as_str()), (500, "10", "509"));
}
