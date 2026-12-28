use std::path::PathBuf;

use bc_proto::{
    Activity, Agent, AgentStatus, Choices, Entry, Flow, Note, NoteKind, PlanRef, Project, ProjectConfig,
    Question, Stage, StallReason, Step, StepKind, Usage, What,
};
use serde_json::json;

use super::*;

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("bc.db")).unwrap();
    (dir, store)
}

fn dir(path: &str) -> FolderSpec {
    FolderSpec { path: path.into(), alias: None, repo: None }
}

fn named(path: &str, alias: &str) -> FolderSpec {
    FolderSpec { alias: Some(alias.into()), ..dir(path) }
}

fn aliases(p: &Project) -> Vec<&str> {
    p.folders.iter().map(|f| f.alias.as_str()).collect()
}

fn primary(p: &Project) -> &str {
    let mut all = p.folders.iter().filter(|f| f.primary);
    let first = all.next().unwrap();
    assert!(all.next().is_none(), "one primary folder only");
    &first.alias
}

fn session(id: &str, p: &Project, folder: usize, status: SessionStatus) -> Session {
    Session {
        id: id.into(),
        project: p.id,
        folder: p.folders[folder].id,
        kind: SessionKind::Claude,
        name: Some("fix".into()),
        title: Some("✳ title".into()),
        cwd: "/w/api/src".into(),
        status,
        claude_id: Some("c-1".into()),
        plan: None,
        usage: Usage::default(),
        started_at: 10,
        ended_at: None,
        live: Live::default(),
    }
}

fn agent(id: &str, p: &Project, status: AgentStatus, ended_at: Option<i64>) -> Agent {
    Agent {
        id: id.into(),
        project: p.id,
        session: Some("s1".into()),
        plan: None,
        role: "review".into(),
        title: "look".into(),
        cwd: "/a".into(),
        backend: "codex".into(),
        model: Some("m".into()),
        effort: None,
        status,
        doing: None,
        used_model: None,
        usage: Usage::default(),
        started_at: 1,
        ended_at,
        stalled_at: None,
        background: vec![],
        waits: false,
        delegated: Default::default(),
    }
}

fn question(p: &Project, agent: Option<&str>) -> Question {
    let choices = Choices { options: vec!["a".into(), "b".into()], recommended: 1, many: true };
    Question {
        id: 0,
        project: p.id,
        session: Some("s1".into()),
        agent: agent.map(str::to_owned),
        text: "Which?".into(),
        choices: agent.map(|_| choices),
        asked_at: 3,
    }
}

fn note(p: &Project, title: &str) -> Note {
    Note {
        id: 0,
        project: p.id,
        session: Some("s1".into()),
        agent: Some("run".into()),
        author: "review (codex)".into(),
        kind: NoteKind::ResultFail,
        title: title.into(),
        body: "b".into(),
        at: 4,
    }
}

/// With a project, a session `s1` and an agent `run` that works.
fn working() -> (tempfile::TempDir, Store, Project) {
    let (dir_, s) = store();
    let p = s.create_project("p", &[dir("/a")]).unwrap();
    s.save_session(&session("s1", &p, 0, SessionStatus::Ended { code: 0 })).unwrap();
    s.add_agent(&agent("run", &p, AgentStatus::Running, None), "brief").unwrap();
    (dir_, s, p)
}

#[track_caller]
fn fails<T>(result: Result<T>, with: &str) {
    let err = format!("{:#}", result.err().expect("should fail"));
    assert!(err.contains(with), "{err:?} does not say {with:?}");
}

#[test]
fn project_names() {
    let (_dir, s) = store();
    let p = s.create_project("  Tienda Ñandú ", &[dir("/w/a")]).unwrap();
    assert_eq!(p.name, "Tienda Ñandú");
    fails(s.create_project("tienda ñANDÚ", &[dir("/w/b")]), "already a project named \"Tienda Ñandú\"");
    fails(s.create_project("  ", &[dir("/w/b")]), "needs a name");
    fails(s.create_project("x", &[]), "at least one folder");
    assert_eq!(s.projects().unwrap(), std::slice::from_ref(&p));

    let other = s.create_project("Other", &[dir("/w/b")]).unwrap();
    fails(s.rename_project(other.id, " TIENDA ñandú"), "already a project");
    fails(s.rename_project(other.id, ""), "needs a name");
    assert_eq!(s.rename_project(other.id, " OTHER ").unwrap().name, "OTHER");
    fails(s.rename_project(99, "x"), "no project with id 99");
    fails(s.project(99), "no project with id 99");
    assert_eq!(s.folder_project(p.folders[0].id).unwrap(), p);
    fails(s.folder_project(99), "no folder with id 99");
}

#[test]
fn folder_aliases() {
    let (_dir, s) = store();
    let folders = [
        dir("/w/one/Api"),
        dir("/w/two/api"),
        named("/w/x", "api-2"),
        dir("/w/Mi código (viejo)"),
        dir("/w/.config"),
        dir("/w/--"),
        dir("/"),
    ];
    let p = s.create_project("p", &folders).unwrap();
    assert_eq!(aliases(&p), ["Api", "api-3", "api-2", "Mi-código-viejo", ".config", "folder", "folder-2"]);
    assert_eq!(p.folders[3].path, PathBuf::from("/w/Mi código (viejo)"));
    assert_eq!(primary(&p), "Api");

    fails(s.add_folder(p.id, &named("/w/y", "API")), "already has a folder with the alias \"API\"");
    fails(s.create_project("q", &[named("/a", "é"), named("/b", "É")]), "already has a folder");
    for bad in ["", " ", "a b", "a:b", "a/b", "-a", "..", "#a", "a,b", "[a]"] {
        fails(s.add_folder(p.id, &named("/w/y", bad)), "can't be the alias");
        fails(s.update_folder(p.folders[0].id, Some(bad), false), "can't be the alias");
    }
    let p = s.add_folder(p.id, &named("/w/y", " año_1.x-y ")).unwrap();
    assert_eq!(p.folders.last().unwrap().alias, "año_1.x-y");
    assert_eq!(s.projects().unwrap().len(), 1, "a failed project leaves nothing");
}

#[test]
fn folder_paths() {
    let (_dir, s) = store();
    fails(s.create_project("p", &[dir("/w/a"), dir("/w/a")]), "/w/a is already in the project");
    let repo = FolderSpec { repo: Some("/w".into()), ..dir("/w/a") };
    let p = s.create_project("p", &[repo]).unwrap();
    assert_eq!(p.folders[0].repo, Some("/w".into()));
    fails(s.add_folder(p.id, &named("/w/a", "other")), "already in the project");
    fails(s.add_folder(99, &dir("/w/z")), "no project with id 99");
    // Nested, and the same path in another project.
    assert_eq!(aliases(&s.add_folder(p.id, &dir("/w/a/b")).unwrap()), ["a", "b"]);
    s.create_project("q", &[dir("/w/a")]).unwrap();
}

#[test]
fn update_folder() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a"), dir("/b"), dir("/c")]).unwrap();
    let [a, b, _] = [0, 1, 2].map(|i| p.folders[i].id);
    let p = s.update_folder(b, Some("back"), true).unwrap();
    assert_eq!((aliases(&p), primary(&p)), (vec!["a", "back", "c"], "back"));
    let p = s.update_folder(b, Some("BACK"), false).unwrap();
    assert_eq!((aliases(&p), primary(&p)), (vec!["a", "BACK", "c"], "BACK"));
    // Nothing of a refused change stays.
    fails(s.update_folder(a, Some("back"), true), "already has a folder");
    assert_eq!(s.project(p.id).unwrap(), p);
    fails(s.update_folder(99, None, true), "no folder with id 99");
}

#[test]
fn remove_folder() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a"), dir("/b"), dir("/c")]).unwrap();
    let [a, b, c] = [0, 1, 2].map(|i| p.folders[i].id);
    s.save_session(&session("s1", &p, 0, SessionStatus::Running)).unwrap();
    s.save_session(&session("s2", &p, 1, SessionStatus::Running)).unwrap();
    fails(s.remove_folder(a), "folder \"a\" has running sessions (1)");

    s.save_session(&session("s1", &p, 0, SessionStatus::Interrupted)).unwrap();
    let p = s.remove_folder(a).unwrap();
    assert_eq!((aliases(&p), primary(&p)), (vec!["b", "c"], "b"));
    let left = s.sessions().unwrap();
    assert_eq!(left.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["s2"]);

    let p = s.remove_folder(c).unwrap();
    assert_eq!(primary(&p), "b");
    fails(s.remove_folder(b), "\"b\" is the only folder of project \"p\"");
    fails(s.remove_folder(c), "no folder");
}

#[test]
fn delete_project_cascades() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a")]).unwrap();
    s.save_session(&session("s1", &p, 0, SessionStatus::Ended { code: 0 })).unwrap();
    s.set_project_setting(p.id, "k", Some(&json!(1))).unwrap();
    s.add_event(Some(p.id), Some("s1"), "session.ended", &json!({})).unwrap();
    s.delete_project(p.id).unwrap();
    assert!(s.projects().unwrap().is_empty());
    assert!(s.sessions().unwrap().is_empty());
    assert_eq!(s.project_setting(p.id, "k").unwrap(), None);
    assert_eq!(s.events(Some(p.id), None, 10).unwrap().len(), 1, "the log stays");
    fails(s.delete_project(p.id), "no project");
    let next = s.create_project("p", &[dir("/a")]).unwrap();
    assert!(next.id > p.id && next.folders[0].id > p.folders[0].id, "ids are not used again");
}

#[test]
fn resolve() {
    let (_dir, s) = store();
    let at = |d: &str, p: Option<&str>| {
        s.resolve(Path::new(d), p).map(|(p, f)| {
            let alias = p.folders.iter().find(|x| x.id == f).unwrap().alias.clone();
            (p.name, alias)
        })
    };
    let is = |p: &str, f: &str| (p.to_string(), f.to_string());
    fails(at("/w", None), "bcode project new <name> <dir>...");
    fails(at("/w", Some("shop")), "bcode project new");

    let shop = s.create_project("Shop", &[dir("/w/shop"), dir("/w/shop/api"), dir("/w/lib")]).unwrap();
    s.create_project("Libs", &[dir("/w/lib"), dir("/w/lib/deep")]).unwrap();
    assert_eq!(at("/w/shop", None).unwrap(), is("Shop", "shop"));
    assert_eq!(at("/w/shop/web/src", None).unwrap(), is("Shop", "shop"));
    assert_eq!(at("/w/shop/api/src", None).unwrap(), is("Shop", "api"));
    // Whole components only.
    assert_eq!(at("/w/shop/api2", None).unwrap(), is("Shop", "shop"));
    fails(at("/w/shop2", None), "/w/shop2 is not in any project");
    assert_eq!(at("/w/lib/deep/x", None).unwrap(), is("Libs", "deep"));
    fails(at("/w/lib/x", None), "several projects: \"Shop\", \"Libs\"; choose one with `--project <name>`");

    assert_eq!(at("/w/lib/deep", Some(" shop ")).unwrap(), is("Shop", "lib"));
    assert_eq!(at("/else", Some("SHOP")).unwrap(), is("Shop", "shop"));
    assert_eq!(at("/w/shop/api", Some(&shop.id.to_string())).unwrap(), is("Shop", "api"));
    fails(at("/w/shop", Some("nope")), "no project \"nope\"; the projects are \"Shop\", \"Libs\"");
    // A name wins over an id.
    s.create_project(&shop.id.to_string(), &[dir("/n")]).unwrap();
    assert_eq!(at("/else", Some(&shop.id.to_string())).unwrap(), is(&shop.id.to_string(), "n"));
}

#[test]
fn sessions() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a"), dir("/b")]).unwrap();
    let mut one = session("one", &p, 0, SessionStatus::Running);
    let two = Session {
        kind: SessionKind::Shell,
        name: None,
        title: None,
        claude_id: None,
        started_at: 5,
        ended_at: Some(6),
        ..session("two", &p, 1, SessionStatus::Ended { code: u32::MAX })
    };
    s.save_session(&one).unwrap();
    s.save_session(&two).unwrap();
    assert_eq!(s.sessions().unwrap(), [two.clone(), one.clone()]);

    one.status = SessionStatus::Interrupted;
    one.name = None;
    one.ended_at = Some(20);
    one.live.state = Activity::Working;
    s.save_session(&one).unwrap();
    one.live = Live::default();
    assert_eq!(s.sessions().unwrap(), [two, one.clone()]);

    s.delete_session("two").unwrap();
    s.delete_session("two").unwrap();
    assert_eq!(s.sessions().unwrap(), [one.clone()]);
    fails(s.save_session(&Session { folder: 99, ..one }), "its project or folder was removed");
}

#[test]
fn values() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a")]).unwrap();
    let v = json!({"a": [1, null, "ñ"], "b": 1.5});
    assert_eq!(s.setting("k").unwrap(), None);
    s.set_setting("k", Some(&json!(1))).unwrap();
    s.set_setting("k", Some(&v)).unwrap();
    s.set_project_setting(p.id, "k", Some(&Value::Null)).unwrap();
    s.set_ui("k", &json!("ui")).unwrap();
    assert_eq!(s.setting("k").unwrap(), Some(v));
    assert_eq!(s.project_setting(p.id, "k").unwrap(), Some(Value::Null), "null is a value");
    assert_eq!(s.ui("k").unwrap(), Some(json!("ui")));

    s.set_setting("k", None).unwrap();
    s.set_project_setting(p.id, "k", None).unwrap();
    assert_eq!(s.setting("k").unwrap(), None);
    assert_eq!(s.project_setting(p.id, "k").unwrap(), None);
    fails(s.set_project_setting(99, "k", Some(&json!(1))), "no project with id 99");
}

#[test]
fn events() {
    let (_dir, s) = store();
    for n in 0..6 {
        s.add_event((n % 2 == 0).then_some(1), Some("s"), "tick", &json!(n)).unwrap();
    }
    let data = |project, before, limit| {
        let events = s.events(project, before, limit).unwrap();
        (events.iter().map(|e| e.data.as_i64().unwrap()).collect::<Vec<_>>(), events.last().map(|e| e.id))
    };
    let (page, last) = data(None, None, 4);
    assert_eq!(page, [5, 4, 3, 2]);
    assert_eq!(data(None, last, 4).0, [1, 0]);
    let (page, last) = data(Some(1), None, 2);
    assert_eq!(page, [4, 2]);
    assert_eq!(data(Some(1), last, usize::MAX).0, [0]);

    let newest = s.events(None, None, 1).unwrap().remove(0);
    assert_eq!((newest.project, newest.session.as_deref(), newest.kind.as_str()), (None, Some("s"), "tick"));
    s.conn.lock().execute("UPDATE events SET at = 100 WHERE id <= 2", []).unwrap();
    assert_eq!(s.prune_events(100).unwrap(), 0);
    assert_eq!(s.prune_events(101).unwrap(), 2);
    assert_eq!(data(None, None, 10).0, [5, 4, 3, 2]);
}

#[test]
fn reopening_keeps_the_data() {
    let (home, s) = store();
    let p = s.create_project("p", &[dir("/b"), dir("/a")]).unwrap();
    let one = session("one", &p, 1, SessionStatus::Ended { code: 3 });
    s.save_session(&one).unwrap();
    s.set_ui("layout", &json!([1])).unwrap();
    drop(s);
    let s = Store::open(&home.path().join("bc.db")).unwrap();
    assert_eq!(s.projects().unwrap(), [p]);
    assert_eq!(s.sessions().unwrap(), [one]);
    assert_eq!(s.ui("layout").unwrap(), Some(json!([1])));
}

#[test]
fn many_threads() {
    let (_dir, s) = store();
    let p = s.create_project("p", &[dir("/a")]).unwrap();
    std::thread::scope(|scope| {
        for t in 0..8 {
            let (s, p) = (&s, &p);
            scope.spawn(move || {
                for n in 0..25 {
                    s.save_session(&session(&format!("{t}-{n}"), p, 0, SessionStatus::Running)).unwrap();
                    s.add_event(Some(p.id), None, "tick", &json!(n)).unwrap();
                    s.sessions().unwrap();
                }
                s.add_folder(p.id, &dir(&format!("/{t}/same"))).unwrap();
            });
        }
    });
    assert_eq!(s.sessions().unwrap().len(), 200);
    assert_eq!(s.events(None, None, 1000).unwrap().len(), 200);
    assert_eq!(s.project(p.id).unwrap().folders.len(), 9);
}

#[test]
fn agents() {
    let (_dir, s, p) = working();
    let mut run = agent("run", &p, AgentStatus::Running, None);
    for (id, ended) in [("a", 10), ("b", 30), ("c", 20)] {
        let failed = AgentStatus::Failed { error: "x".into() };
        s.add_agent(&agent(id, &p, failed, Some(ended)), "brief").unwrap();
    }
    let ids = |ended| s.agents(ended).unwrap().into_iter().map(|a| a.id).collect::<Vec<_>>();
    assert_eq!(ids(2), ["run", "b", "c"]);
    assert_eq!((ids(0).len(), ids(usize::MAX).len()), (1, 4));

    run.status = AgentStatus::Stalled { reason: StallReason::UsageLimit, detail: "5pm".into() };
    (run.backend, run.model, run.effort) = ("claude".into(), None, Some("high".into()));
    s.save_agent(&run, None).unwrap();
    assert_eq!(s.agent("run").unwrap().as_ref(), Some(&run));
    (run.status, run.ended_at) = (AgentStatus::Done, Some(40));
    s.save_agent(&run, Some("fine")).unwrap();
    s.save_agent(&run, None).unwrap();
    assert_eq!(s.agent_answer("run").unwrap().as_deref(), Some("fine"));
    assert_eq!((s.agent("nope").unwrap(), s.agent_answer("a").unwrap()), (None, None));
    fails(s.add_agent(&run, "again"), "cannot save the agent");
    fails(s.add_agent(&Agent { id: "z".into(), project: 99, ..run }, ""), "its project was removed");
    assert!(s.delete_agent("run").unwrap() && !s.delete_agent("run").unwrap());
}

#[test]
fn transcripts() {
    let (_dir, s, _) = working();
    let entry = |n: usize| Entry { at: n as i64, what: What::Text { text: "x".repeat(n) } };
    let all: Vec<_> = (0..50).map(entry).collect();
    s.add_entries("run", 0, &all[..20]).unwrap();
    s.add_entries("run", 20, &all[20..]).unwrap();
    fails(s.add_entries("run", 49, &all[..2]), "");
    assert_eq!(s.entries("run", 0, usize::MAX).unwrap(), all);
    assert_eq!(s.entries("run", 45, usize::MAX).unwrap(), all[45..]);
    assert_eq!(s.entries("run", 50, usize::MAX).unwrap(), []);
    // In parts, always with something.
    for max in [0, 200] {
        let mut read = vec![];
        loop {
            let part = s.entries("run", read.len() as u64, max).unwrap();
            assert!(part.len() < 20);
            if part.is_empty() {
                break;
            }
            read.extend(part);
        }
        assert_eq!(read, all);
    }
    s.delete_agent("run").unwrap();
    assert_eq!(s.entries("run", 0, 1000).unwrap(), []);
}

#[test]
fn the_secrets_of_an_agent_are_not_kept() {
    let (_dir, s, p) = working();
    let key = "hunter2secret9";
    let secret = format!("con password={key} ahí");
    let error = AgentStatus::Failed { error: secret.clone() };
    let a = agent("leaky", &p, error, None);
    s.add_agent(&a, &secret).unwrap();
    s.save_agent(&a, Some(&secret)).unwrap();
    let text = || secret.clone();
    let all = [
        What::Note { text: text() },
        What::Phase { text: text() },
        What::Brief { role: "x".into(), text: text() },
        What::Text { text: text() },
        What::Tool { id: "1".into(), name: "Bash".into(), summary: text(), input: text() },
        What::ToolResult { id: "1".into(), output: text(), error: false },
        What::Output { text: text() },
    ]
    .map(|what| Entry { at: 1, what });
    s.add_entries("leaky", 0, &all).unwrap();
    let kept = format!("{:?}", s.entries("leaky", 0, usize::MAX).unwrap());
    assert_eq!(kept.matches("con password=[REDACTED] ahí").count(), 8, "{kept}");
    let conn = s.conn.lock();
    let row: String = conn
        .query_row("SELECT brief || answer || status FROM agents WHERE id = 'leaky'", [], |r| r.get(0))
        .unwrap();
    assert!(!kept.contains(key) && !row.contains(key), "{row}");
    assert_eq!(row.matches("[REDACTED]").count(), 3, "{row}");
}

#[test]
fn questions() {
    let (_dir, s, p) = working();
    let one = s.add_question(question(&p, Some("run"))).unwrap();
    let two = s.add_question(question(&p, None)).unwrap();
    assert_eq!((one.id, two.id), (1, 2));
    assert_eq!(s.pending_questions().unwrap(), [one, two]);
    s.close_question(1, Some("a")).unwrap();
    s.close_question(1, None).unwrap();
    assert_eq!(s.question_outcome(1).unwrap(), Some(Outcome::Answered("a".into())));
    assert_eq!(s.question_outcome(2).unwrap(), Some(Outcome::Pending));
    s.close_question(2, None).unwrap();
    assert_eq!(s.question_outcome(2).unwrap(), Some(Outcome::Dismissed));
    assert_eq!((s.question_outcome(3).unwrap(), s.pending_questions().unwrap()), (None, vec![]));
    fails(s.add_question(Question { project: 99, ..question(&p, None) }), "its project was removed");
}

#[test]
fn notes() {
    let (_dir, s, p) = working();
    let kinds = [
        NoteKind::Info,
        NoteKind::Risk,
        NoteKind::Nit,
        NoteKind::Handoff,
        NoteKind::ResultOk,
        NoteKind::ResultFail,
    ];
    let all = kinds.map(|kind| s.add_note(Note { kind, ..note(&p, "t") }).unwrap());
    assert_eq!(s.notes(p.id, 100).unwrap(), all);
    assert_eq!(s.notes(p.id, 2).unwrap(), all[4..]);
    assert_eq!(s.notes(99, 2).unwrap(), []);
    // Fewer if they are huge.
    for _ in 0..3 {
        s.add_note(Note { body: "x".repeat(3 << 20), ..note(&p, "long") }).unwrap();
    }
    assert_eq!(s.notes(p.id, 100).unwrap().len(), 2);
    fails(s.add_note(note(&Project { id: 99, ..p }, "t")), "its project was removed");
}

#[test]
fn what_agents_leave_outlives_them() {
    let (_dir, s, p) = working();
    s.add_question(question(&p, Some("run"))).unwrap();
    s.add_note(note(&p, "t")).unwrap();
    s.delete_session("s1").unwrap();
    assert_eq!(s.agent("run").unwrap().unwrap().session, None);
    assert_eq!(s.pending_questions().unwrap()[0].session, None);
    s.delete_agent("run").unwrap();
    assert_eq!(s.pending_questions().unwrap()[0].agent, None);
    let left = s.notes(p.id, 10).unwrap().remove(0);
    assert_eq!((left.session, left.agent, left.author.as_str()), (None, None, "review (codex)"));
    s.delete_project(p.id).unwrap();
    assert_eq!((s.notes(p.id, 10).unwrap().len(), s.question_outcome(1).unwrap()), (0, None));
}

#[test]
fn old_agents_and_questions_are_forgotten() {
    let (_dir, s, p) = working();
    for (id, ended) in [("old", 99), ("new", 100)] {
        s.add_agent(&agent(id, &p, AgentStatus::Done, Some(ended)), "").unwrap();
    }
    s.add_entries("old", 0, &[Entry { at: 1, what: What::Phase { text: "x".into() } }]).unwrap();
    for id in 1..=3 {
        s.add_question(question(&p, Some("old"))).unwrap();
        if id < 3 {
            s.close_question(id, None).unwrap();
        }
    }
    s.conn.lock().execute("UPDATE questions SET closed_at = 99 WHERE id = 1", []).unwrap();
    s.forget_agents(100).unwrap();
    assert_eq!(s.agents(9).unwrap().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["run", "new"]);
    assert_eq!(s.entries("old", 0, 9).unwrap(), []);
    let outcomes = [1, 2, 3].map(|id| s.question_outcome(id).unwrap());
    assert_eq!(outcomes, [None, Some(Outcome::Dismissed), Some(Outcome::Pending)]);
}

#[test]
fn backends_and_prompts() {
    let (_dir, s) = store();
    s.set_backend("b", Some(&json!({"command": "x"}))).unwrap();
    s.set_backend("a", Some(&json!({"command": "y"}))).unwrap();
    s.set_backend("b", Some(&json!({"command": "z"}))).unwrap();
    s.set_backend("a", None).unwrap();
    assert_eq!(s.backends().unwrap(), [("b".to_owned(), json!({"command": "z"}))].into());
    s.conn.lock().execute("INSERT INTO prompt_overrides VALUES ('role.read', 'Read')", []).unwrap();
    assert_eq!(s.prompt_overrides().unwrap()["role.read"], "Read");
    s.conn.lock().execute("UPDATE backends SET spec = '{'", []).unwrap();
    fails(s.backends(), "backend \"b\" is damaged");
}

#[test]
fn a_database_of_the_first_version() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bc.db");
    let s = Store { conn: Mutex::new(db::open(&path, &db::MIGRATIONS[..1]).unwrap()) };
    let p = s.create_project("p", &[dir("/a")]).unwrap();
    let one = session("s1", &p, 0, SessionStatus::Interrupted);
    s.conn
        .lock()
        .execute(
            "INSERT INTO sessions (id, project, folder, kind, name, title, cwd, status, claude_id, started_at)
             VALUES ('s1', 1, 1, 'claude', 'fix', '✳ title', '/w/api/src', 'interrupted', 'c-1', 10)",
            [],
        )
        .unwrap();
    s.add_event(Some(p.id), Some("s1"), "tick", &json!(1)).unwrap();
    s.set_setting("k", Some(&json!(2))).unwrap();
    drop(s);

    let s = Store::open(&path).unwrap();
    assert!(home.path().join("bc.db.v1.bak").exists());
    assert_eq!((s.projects().unwrap(), s.sessions().unwrap()), (vec![p.clone()], vec![one]));
    assert_eq!((s.events(None, None, 9).unwrap().len(), s.setting("k").unwrap()), (1, Some(json!(2))));
    assert!(s.agents(9).unwrap().is_empty() && s.backends().unwrap().is_empty());
    s.add_agent(&agent("run", &p, AgentStatus::Running, None), "").unwrap();
    assert_eq!(s.agents(9).unwrap()[0].session.as_deref(), Some("s1"));
}

fn queue(s: &Store) -> Vec<String> {
    s.tasks().unwrap().into_iter().map(|t| t.text).collect()
}

/// What this one adds, beyond the cases above.
#[test]
fn tasks() {
    let (_dir, s, p) = working();
    assert_eq!(s.tasks().unwrap(), []);
    let first = s.add_task(p.id, "first\nbody\n", None).unwrap();
    assert_eq!((first.project, first.text.as_str(), &first.session), (p.id, "first\nbody", &None));
    let second = s.add_task(p.id, "second", Some("s1")).unwrap();
    let third = s.add_task(p.id, "third", None).unwrap();
    fails(s.add_task(p.id, "  ", None), "the task is empty");
    fails(s.add_task(99, "x", None), "no project with id 99");
    fails(s.add_task(p.id, "x", Some("nope")), "no Claude session nope");
    assert_eq!(s.tasks().unwrap(), [first.clone(), second.clone(), third.clone()]);

    s.move_task(third.id, 0).unwrap();
    assert_eq!(queue(&s), ["third", "first\nbody", "second"]);
    s.move_task(third.id, 1).unwrap();
    assert_eq!(queue(&s), ["first\nbody", "third", "second"]);
    s.move_task(first.id, 99).unwrap();
    assert_eq!(queue(&s), ["third", "second", "first\nbody"]);
    s.add_task(p.id, "fourth", None).unwrap();
    assert_eq!(queue(&s).last().unwrap(), "fourth");

    let changed = s.update_task(second.id, " 2nd ", None).unwrap();
    assert_eq!((changed.text.as_str(), changed.session), ("2nd", None));
    fails(s.update_task(second.id, "", None), "the task is empty");
    assert_eq!(s.remove_task(third.id).unwrap().text, "third");
    fails(s.remove_task(third.id), "no task t");
    assert_eq!(queue(&s), ["2nd", "first\nbody", "fourth"]);

    // Every project has its own.
    let other = s.create_project("Other", &[dir("/o")]).unwrap();
    fails(s.add_task(other.id, "x", Some("s1")), "no Claude session s1");
    s.add_task(other.id, "x", None).unwrap();
    s.move_task(first.id, 0).unwrap();
    assert_eq!(queue(&s), ["first\nbody", "2nd", "fourth", "x"]);
    // Whoever is left takes the task of a session that is gone.
    s.update_task(first.id, "first", Some("s1")).unwrap();
    s.delete_session("s1").unwrap();
    assert_eq!(s.tasks().unwrap()[0].session, None);
    s.delete_project(p.id).unwrap();
    assert_eq!(queue(&s), ["x"]);
}

fn flow(id: &str, plan: Option<PlanRef>) -> Flow {
    Flow {
        id: id.into(),
        session: Some("s1".into()),
        agent: None,
        plan,
        project: 1,
        task: None,
        stage: Stage::Working,
        revision: 1,
        since: 0,
        summary: None,
        review: None,
        round: 0,
        max_rounds: 0,
        checks: vec![],
        dismissed: vec![],
        reason: None,
        repos: vec![],
    }
}

#[test]
fn flows() {
    let (_dir, s, p) = working();
    let task = s.add_task(p.id, "do it", None).unwrap();
    let one = flow("s1", None);
    s.save_flow(&one, &json!({"stage": "working"}), Some(task.id)).unwrap();
    assert_eq!((s.tasks().unwrap(), s.flows().unwrap().len()), (vec![], 1));
    s.save_flow(&one, &json!({"stage": "checking"}), None).unwrap();
    let saved = vec![("s1".to_owned(), json!({"stage": "checking"}))];
    assert_eq!(s.flows().unwrap(), saved);
    // A task is taken once, and nothing changes if it was already.
    fails(s.save_flow(&one, &json!({}), Some(task.id)), "no task t");
    assert_eq!(s.flows().unwrap(), saved);
    let nope = Flow { session: Some("nope".into()), ..flow("nope", None) };
    fails(s.save_flow(&nope, &json!({}), None), "flow nope: what it belongs to was removed");
    s.delete_flow("s1").unwrap();
    s.delete_flow("s1").unwrap();
    assert_eq!(s.flows().unwrap(), []);
    s.save_flow(&one, &json!({}), None).unwrap();
    s.delete_session("s1").unwrap();
    assert_eq!(s.flows().unwrap(), [], "they go with their session");
}

#[test]
fn plans() {
    let (_dir, s, p) = working();
    let state = |n: i32| json!({ "n": n });
    s.add_plan("m9", p.id, "name: m9", &state(1)).unwrap();
    s.add_plan("m8", p.id, "name: m8", &state(2)).unwrap();
    s.save_plan("m9", &state(3)).unwrap();
    let plan = |id: &str, n| StoredPlan { id: id.into(), state: state(n) };
    assert_eq!(s.plans().unwrap(), [plan("m9", 3), plan("m8", 2)]);
    assert_eq!(s.plan_source("m9").unwrap().as_deref(), Some("name: m9"));
    assert_eq!(s.plan_source("m7").unwrap(), None);
    fails(s.save_plan("m7", &state(1)), "it was removed");
    fails(s.add_plan("m7", 99, "", &state(1)), "no project with id 99");

    let api = PlanRef::stage("m9", "api");
    let mut one = session("s1", &p, 0, SessionStatus::Interrupted);
    one.plan = Some(api.clone());
    s.save_session(&one).unwrap();
    let end = PlanRef { plan: "m9".into(), stage: None };
    for (id, plan) in [("a", &api), ("b", &end)] {
        let work = agent(id, &p, AgentStatus::Done, Some(5));
        s.add_agent(&Agent { plan: Some(plan.clone()), ..work }, "").unwrap();
    }
    assert_eq!(s.sessions().unwrap(), [one]);
    let ids =
        |stage| s.plan_agents("m9", stage).unwrap().into_iter().map(|a| (a.id, a.plan)).collect::<Vec<_>>();
    assert_eq!(ids(None), [("a".into(), Some(api.clone())), ("b".into(), Some(end))]);
    assert_eq!(ids(Some("api")), [("a".into(), Some(api.clone()))]);
    s.forget_agents(100).unwrap();
    assert_eq!(ids(None).len(), 2, "they stay as long as the plan");

    // The flow of a stage goes with the plan, not with the session.
    s.save_flow(&flow("m9/api", Some(api)), &json!({}), None).unwrap();
    s.delete_session("s1").unwrap();
    assert_eq!(s.flows().unwrap().len(), 1);
    s.delete_plan("m9").unwrap();
    assert_eq!((s.flows().unwrap(), s.plans().unwrap()), (vec![], vec![plan("m8", 2)]));
    assert_eq!(s.agent("a").unwrap().unwrap().plan, None);
    s.delete_project(p.id).unwrap();
    assert_eq!(s.plans().unwrap(), []);
}

#[test]
fn a_plan_takes_the_place_of_another() {
    let (_dir, s, p) = working();
    s.add_plan("m9", p.id, "old", &json!(1)).unwrap();
    s.save_flow(&flow("m9/api", Some(PlanRef::stage("m9", "api"))), &json!({}), None).unwrap();
    s.add_plan("m9", p.id, "new", &json!(2)).unwrap();
    assert_eq!(s.plan_source("m9").unwrap().as_deref(), Some("new"));
    assert_eq!((s.plans().unwrap().len(), s.flows().unwrap()), (1, vec![]));
}

#[test]
fn the_flows_of_the_third_version() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bc.db");
    let conn = db::open(&path, &db::MIGRATIONS[..3]).unwrap();
    conn.execute_batch(
        "INSERT INTO projects VALUES (1, 'p', 'p', 1);
         INSERT INTO project_folders VALUES (1, 1, 'a', 'a', '/a', NULL, 1);
         INSERT INTO sessions (id, project, folder, kind, cwd, status, started_at)
             VALUES ('s1', 1, 1, 'claude', '/a', 'running', 1);",
    )
    .unwrap();
    let state = r#"{"machine":{"flow":{"session":"s1","round":2},"group":0}}"#;
    conn.execute("INSERT INTO flows VALUES ('s1', ?1, 1)", [state]).unwrap();
    drop(conn);

    let s = Store::open(&path).unwrap();
    let flow = json!({"machine": {"flow": {"id": "s1", "session": "s1", "round": 2}, "group": 0}});
    assert_eq!(s.flows().unwrap(), [("s1".to_owned(), flow)]);
    s.delete_session("s1").unwrap();
    assert_eq!(s.flows().unwrap(), []);
}

/// The cases of that are not about its files.
#[test]
fn project_config() {
    let (_dir, s) = store();
    let p = s.create_project("Shop", &[dir("/w/api")]).unwrap();
    assert_eq!(p.config, ProjectConfig::default());
    let config = ProjectConfig {
        checks: vec![vec![Step::new(StepKind::Tests)]],
        auto_approve: true,
        read_guard: None,
        ..ProjectConfig::default()
    };
    s.set_config(p.id, &config).unwrap();
    assert_eq!(s.project(p.id).unwrap().config, config);
    assert_eq!(s.projects().unwrap()[0].config, config);
    let other = s.create_project("Other", &[dir("/o")]).unwrap();
    assert_eq!(other.config, ProjectConfig::default(), "each project has its own");
    fails(s.set_config(99, &config), "no project with id 99");
    // One that cannot be read must not hide the project.
    s.set_project_setting(p.id, "config", Some(&json!({"max_rounds": "many"}))).unwrap();
    assert_eq!(s.project(p.id).unwrap().config, ProjectConfig::default());
}

#[test]
fn the_notes_of_an_agent() {
    let (_dir, s, p) = working();
    s.add_note(Note { agent: None, ..note(&p, "of nobody") }).unwrap();
    let of_run = |title| Note { agent: Some("run".into()), ..note(&p, title) };
    let mine = ["one", "two"].map(|title| s.add_note(of_run(title)).unwrap());
    assert_eq!(s.agent_notes("run").unwrap(), mine);
    assert_eq!(s.agent_notes("other").unwrap(), []);
}

#[test]
fn a_flow_stored_before_the_review_loads_without_one() {
    let mut stored = serde_json::to_value(flow("k", None)).unwrap();
    stored.as_object_mut().unwrap().remove("review");
    let loaded: Flow = serde_json::from_value(stored).unwrap();
    assert_eq!(loaded.review, None);
}
