use std::sync::Arc;

use bc_domain::memory::{clean_draft, phrases};
use bc_proto::{
    Agent, AgentStatus, Live, MemoryKind, MemorySource, PlanRef, Proposed, Session, SessionKind,
    SessionStatus, Usage,
};
use rusqlite::Connection;
use serde_json::json;

use super::*;
use crate::FolderSpec;
use crate::db::{self, MIGRATIONS};

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("bc.db")).unwrap();
    (dir, store)
}

fn project(s: &Store, name: &str) -> ProjectId {
    let folder = FolderSpec { path: format!("/w/{name}").into(), alias: None, repo: None };
    s.create_project(name, &[folder]).unwrap().id
}

fn draft(title: &str, content: &str) -> MemoryDraft {
    clean_draft(MemoryDraft { title: title.into(), content: content.into(), ..Default::default() }).unwrap()
}

fn topic(mut d: MemoryDraft, key: &str) -> MemoryDraft {
    d.topic = Some(key.into());
    d
}

fn by(author: &str) -> Provenance {
    Provenance { author: author.into(), ..Default::default() }
}

fn proposal_id(p: Proposed) -> ProposalId {
    match p {
        Proposed::New(p) => p.id,
        Proposed::Known(why) => panic!("expected a new proposal, got: {why}"),
    }
}

fn known(p: Proposed) -> String {
    match p {
        Proposed::Known(why) => why,
        Proposed::New(p) => panic!("expected a known one, got p{}", p.id),
    }
}

#[track_caller]
fn fails<T: std::fmt::Debug>(result: Result<T>, with: &str) {
    let err = format!("{:#}", result.expect_err("should fail"));
    assert!(err.contains(with), "{err:?} does not say {with:?}");
}

fn titles(ms: &[Memory]) -> Vec<&str> {
    ms.iter().map(|m| m.draft.title.as_str()).collect()
}

/// Cases of of the provenance test.
#[test]
fn a_memory_comes_back_with_its_provenance() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let prov = Provenance {
        author: "claude/sonnet".into(),
        source: MemorySource::Proposal,
        plan: Some(PlanRef { plan: "plan-x".into(), stage: Some("A1".into()) }),
        ..Default::default()
    };
    let m = s.add_memory(p, &draft("Usamos Postgres 16", "Postgres 16 como base."), false, &prov).unwrap();
    assert_eq!(
        (m.draft.kind, m.revision, m.pinned, m.by.clone()),
        (MemoryKind::Fact, 1, false, prov.clone())
    );
    assert_eq!(s.memory(p, m.id).unwrap(), Some(m.clone()));
    assert_eq!(s.memories(p, None).unwrap(), std::slice::from_ref(&m));
    let found = s.find_memories(p, "postgres base", None, 5).unwrap();
    assert_eq!(found, [m]);
}

#[test]
fn another_project_never_sees_or_changes_a_memory() {
    let (_dir, s) = store();
    let (a, b) = (project(&s, "alpha"), project(&s, "beta"));
    let ma = s.add_memory(a, &draft("Secreto de alpha", "alpha usa la clave X"), false, &by("you")).unwrap();
    s.add_memory(b, &draft("Beta", "beta usa la clave Y"), false, &by("you")).unwrap();

    let found = s.find_memories(b, "clave", None, 10).unwrap();
    assert_eq!(titles(&found), ["Beta"]);
    assert_eq!(s.memories(b, None).unwrap().len(), 1);

    let gone = format!("there is no memory m{} in this project", ma.id);
    assert_eq!(s.memory(b, ma.id).unwrap(), None);
    fails(s.edit_memory(b, ma.id, &draft("robado", "x"), "you"), &gone);
    fails(s.pin_memory(b, ma.id, true), &gone);
    fails(s.remove_memory(b, ma.id), &gone);
    fails(s.memory_revisions(b, ma.id), &gone);
    assert_eq!(s.memory(a, ma.id).unwrap().unwrap().draft.title, "Secreto de alpha", "alpha keeps it");
}

#[test]
fn reads_of_an_unknown_project_are_empty() {
    let (_dir, s) = store();
    assert!(s.find_memories(99, "algo", None, 5).unwrap().is_empty());
    assert!(s.memories(99, None).unwrap().is_empty());
    assert!(s.recent_memories(99, None, 5).unwrap().is_empty());
    assert!(s.proposals(99).unwrap().is_empty());
    fails(s.add_memory(99, &draft("a", "b"), false, &by("you")), "there is no project with id 99");
}

/// The pin it keeps.
#[test]
fn a_topic_that_is_saved_again_is_its_next_revision() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let first = s
        .add_memory(p, &topic(draft("Formato de fechas", "ISO 8601 UTC"), "conv/fechas"), true, &by("a"))
        .unwrap();
    let second = s
        .add_memory(
            p,
            &topic(draft("Formato de fechas", "ISO 8601 con zona local"), "conv/fechas"),
            false,
            &by("b"),
        )
        .unwrap();
    assert_eq!(first.id, second.id, "same topic, same memory");
    assert_eq!((second.revision, second.pinned, second.by.author.as_str()), (2, true, "b"));
    assert_eq!(s.memories(p, None).unwrap().len(), 1);
    let history = s.memory_revisions(p, first.id).unwrap();
    assert_eq!(history.iter().map(|r| r.revision).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(history[0].draft.content, "ISO 8601 UTC");
    assert_eq!(
        (history[1].draft.content.as_str(), history[1].author.as_str()),
        ("ISO 8601 con zona local", "b")
    );
}

#[test]
fn an_edit_is_a_revision_and_nothing_else_changes_nothing() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m = s.add_memory(p, &draft("Original", "contenido uno"), false, &by("a")).unwrap();
    let same = s.edit_memory(p, m.id, &m.draft, "b").unwrap();
    assert_eq!(same.revision, 1, "the same draft is not a new revision");
    let changed = s.edit_memory(p, m.id, &draft("Cambiado", "contenido dos"), "b").unwrap();
    assert_eq!(
        (changed.revision, changed.draft.title.as_str(), changed.by.author.as_str()),
        (2, "Cambiado", "b")
    );
    assert_eq!(changed.by.source, m.by.source, "the rest of the provenance stays");
    assert_eq!(s.memory_revisions(p, m.id).unwrap().len(), 2);
}

#[test]
fn pin_remove_and_history_keep_their_meaning() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m = s.add_memory(p, &draft("Original", "contenido"), false, &by("a")).unwrap();
    let other = s.add_memory(p, &draft("Otra", "contenido"), false, &by("a")).unwrap();
    s.pin_memory(p, other.id, true).unwrap();
    let all = s.memories(p, None).unwrap();
    assert_eq!(titles(&all), ["Otra", "Original"], "pinned first");

    let removed = s.remove_memory(p, other.id).unwrap();
    assert_eq!(removed.id, other.id);
    assert_eq!(s.memory(p, other.id).unwrap(), None);
    assert!(s.find_memories(p, "otra", None, 5).unwrap().is_empty(), "out of the index");
    assert_eq!(s.memories(p, None).unwrap().len(), 1);
    // The title and topic are free again.
    s.add_memory(p, &draft("Otra", "nueva"), false, &by("a")).unwrap();
    assert_eq!(s.memories(p, None).unwrap().len(), 2);
    assert_eq!(s.memory_revisions(p, m.id).unwrap().len(), 1);
}

#[test]
fn a_removed_memory_is_not_edited_or_pinned_again() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m = s.add_memory(p, &draft("Algo", "texto"), false, &by("a")).unwrap();
    s.remove_memory(p, m.id).unwrap();
    fails(s.pin_memory(p, m.id, true), "there is no memory");
    fails(s.remove_memory(p, m.id), "there is no memory");
}

/// The index follows every change: no old words, the new ones found.
#[test]
fn the_index_follows_edits_and_removals() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m =
        s.add_memory(p, &draft("Canary", "despliegue gradual del 5 por ciento"), false, &by("a")).unwrap();
    assert_eq!(s.find_memories(p, "despliegue", None, 5).unwrap().len(), 1);
    s.edit_memory(p, m.id, &draft("Blue green", "cambio instantáneo de versiones"), "a").unwrap();
    assert!(s.find_memories(p, "despliegue", None, 5).unwrap().is_empty());
    assert_eq!(s.find_memories(p, "instantaneo", None, 5).unwrap().len(), 1, "accents both ways");
    s.remove_memory(p, m.id).unwrap();
    assert!(s.find_memories(p, "instantaneo", None, 5).unwrap().is_empty());
}

#[test]
fn a_folder_must_belong_to_the_project() {
    let (_dir, s) = store();
    let (a, b) = (project(&s, "alpha"), project(&s, "beta"));
    let folder_of_b = s.project(b).unwrap().folders[0].id;
    let mut d = draft("Con carpeta", "texto");
    d.folder = Some(folder_of_b);
    fails(s.add_memory(a, &d, false, &by("a")), &format!("there is no folder {folder_of_b} in this project"));
    let own = s.project(a).unwrap().folders[0].id;
    d.folder = Some(own);
    let m = s.add_memory(a, &d, false, &by("a")).unwrap();
    assert_eq!(m.draft.folder, Some(own));
}

#[test]
fn proposals_queue_are_deduplicated_and_approved_once() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let prov =
        Provenance { author: "claude/haiku".into(), source: MemorySource::Proposal, ..Default::default() };
    let p1 = proposal_id(s.propose(p, &draft("Redis Streams pierde mensajes", "ack tardío"), &prov).unwrap());
    assert_eq!(
        known(s.propose(p, &draft("redis  streams pierde mensajes", "otra"), &prov).unwrap()),
        format!("it is already proposed as p{p1}")
    );
    let p2 = proposal_id(s.propose(p, &draft("Otro hecho", "x"), &by("you")).unwrap());
    assert_eq!(s.proposals(p).unwrap().len(), 2);

    let edited = s.edit_proposal(p, p2, &draft("Otro hecho", "y")).unwrap();
    assert_eq!(edited.draft.content, "y");
    let approved = s.approve(p, &[p1, p2]).unwrap();
    assert_eq!(titles(&approved), ["Redis Streams pierde mensajes", "Otro hecho"]);
    assert_eq!(approved[0].by, prov, "the provenance goes along");

    // Approving again returns the memory it became; nothing is saved twice.
    assert_eq!(s.approve(p, &[p1]).unwrap()[0].id, approved[0].id);
    assert_eq!(s.memories(p, None).unwrap().len(), 2);
    assert_eq!(s.proposals(p).unwrap(), []);
    assert_eq!(
        known(s.propose(p, &draft("Otro hecho", "z"), &by("a")).unwrap()),
        format!("it is already saved as m{}", approved[1].id)
    );
    assert_eq!(s.proposal(p, p1).unwrap(), None, "approved ones are not waiting");
}

#[test]
fn a_proposal_that_is_saved_or_has_the_same_topic_and_content_is_known() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m = s.add_memory(p, &topic(draft("Formato", "ISO"), "conv/fechas"), false, &by("a")).unwrap();
    // Same title key as nothing saved, no topic: a new proposal.
    proposal_id(s.propose(p, &draft("Formato de fechas", "distinto"), &by("a")).unwrap());
    let same_topic = topic(draft("Otro título", "ISO"), "conv/fechas");
    assert_eq!(
        known(s.propose(p, &same_topic, &by("a")).unwrap()),
        format!("it is already saved as m{}", m.id)
    );
    let fresh = topic(draft("Otro título", "otro contenido"), "conv/fechas");
    proposal_id(s.propose(p, &fresh, &by("a")).unwrap());
}

#[test]
fn a_proposal_that_is_not_here_or_closed_fails_with_its_reason() {
    let (_dir, s) = store();
    let (a, b) = (project(&s, "alpha"), project(&s, "beta"));
    let p1 = proposal_id(s.propose(a, &draft("Uno", "x"), &by("a")).unwrap());
    fails(s.approve(b, &[p1]), &format!("there is no proposal p{p1} in this project"));
    fails(s.edit_proposal(b, p1, &draft("Uno", "y")), "there is no proposal");
    fails(s.reject(b, &[p1], "no"), "there is no proposal");
    s.reject(a, &[p1], "no aplica").unwrap();
    fails(s.approve(a, &[p1]), "was rejected");
    fails(s.reject(a, &[p1], "otra vez"), "was rejected");
    fails(s.edit_proposal(a, p1, &draft("Uno", "y")), "was rejected");
    fails(s.approve(a, &[999]), "there is no proposal p999");
}

/// Approval is one transaction: a proposal that fails leaves all of them pending.
#[test]
fn a_failed_approve_leaves_every_proposal_pending() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let p1 = proposal_id(s.propose(p, &draft("Uno", "x"), &by("a")).unwrap());
    let p2 = proposal_id(s.propose(p, &draft("Dos", "x"), &by("a")).unwrap());
    let p3 = proposal_id(s.propose(p, &draft("Tres", "x"), &by("a")).unwrap());
    s.reject(p, &[p2], "no").unwrap();
    fails(s.approve(p, &[p1, p2, p3]), &format!("p{p2} was rejected"));
    assert_eq!(s.proposals(p).unwrap().iter().map(|q| q.id).collect::<Vec<_>>(), [p1, p3]);
    assert!(s.memories(p, None).unwrap().is_empty(), "nothing was saved");
    assert_eq!(s.memory_counts().unwrap()[0].memories, 0);
}

#[test]
fn a_failed_reject_leaves_every_proposal_pending() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let p1 = proposal_id(s.propose(p, &draft("Uno", "x"), &by("a")).unwrap());
    let p2 = proposal_id(s.propose(p, &draft("Dos", "x"), &by("a")).unwrap());
    fails(s.reject(p, &[p1, 999], "no"), "there is no proposal p999");
    assert_eq!(s.proposals(p).unwrap().len(), 2, "p1 is still pending");
    let _ = p2;
}

#[test]
fn the_last_rejected_titles_are_the_first() {
    let (_dir, s) = store();
    let (p, other) = (project(&s, "alpha"), project(&s, "beta"));
    for title in ["Uno", "Dos", "Tres"] {
        let id = proposal_id(s.propose(p, &draft(title, "x"), &by("a")).unwrap());
        s.reject(p, &[id], "").unwrap();
    }
    s.propose(p, &draft("Pendiente", "x"), &by("a")).unwrap();
    assert_eq!(s.rejected_titles(p, 2).unwrap(), ["Tres", "Dos"]);
    assert!(s.rejected_titles(other, 9).unwrap().is_empty());
}

#[test]
fn empty_lists_mean_all_that_wait() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    for title in ["Uno", "Dos", "Tres"] {
        s.propose(p, &draft(title, "x"), &by("a")).unwrap();
    }
    let p4 = proposal_id(s.propose(p, &draft("Cuatro", "x"), &by("a")).unwrap());
    s.reject(p, &[p4], "no").unwrap();
    assert_eq!(s.reject(p, &[], "fuera").unwrap(), 3);
    assert!(s.proposals(p).unwrap().is_empty());
    proposal_id(s.propose(p, &draft("Cinco", "x"), &by("a")).unwrap());
    let all = s.approve(p, &[]).unwrap();
    assert_eq!(titles(&all), ["Cinco"]);
    assert_eq!(s.approve(p, &[]).unwrap(), [], "nothing waits, nothing is saved");
}

#[test]
fn the_search_fills_with_the_keywords_that_are_not_stopwords() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    s.add_memory(
        p,
        &draft("Canary del 5 por ciento", "deploy canary de 5 por ciento del trafico"),
        false,
        &by("a"),
    )
    .unwrap();
    s.add_memory(p, &draft("Redis streams", "webhooks en redis streams"), false, &by("a")).unwrap();
    let res = s.search_memories(p, "¿cómo hacemos canary?", None, 5).unwrap();
    assert_eq!(res.strict, 0, "the strict search needs every word");
    assert!(res.memories.first().is_some_and(|m| m.draft.title.contains("Canary")), "{res:?}");
}

#[test]
fn a_strict_search_says_how_many_hits_it_had() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    for i in 0..4 {
        s.add_memory(p, &draft(&format!("Regla {i}"), "gotcha con el cache"), false, &by("a")).unwrap();
    }
    let res = s.search_memories(p, "cache gotcha", None, 10).unwrap();
    assert_eq!((res.strict, res.memories.len()), (4, 4));
    assert_eq!(s.search_memories(p, "cache", Some(MemoryKind::Fact), 10).unwrap().memories.len(), 4);
    assert!(s.search_memories(p, "cache", Some(MemoryKind::Gotcha), 10).unwrap().memories.is_empty());
}

/// No query may break FTS5, and the search finds nothing for an empty one.
#[test]
fn no_query_text_breaks_the_search() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    s.add_memory(p, &draft("Canary", "5 por ciento"), false, &by("a")).unwrap();
    let nasty = [
        "\"",
        "\"\"",
        "*",
        "-",
        "NEAR(a b)",
        "a AND",
        "OR",
        "NOT x",
        "(((",
        ")))",
        "a:b",
        "^x",
        "x*",
        "\u{1F680}",
        "'; DROP TABLE memories; --",
        "col:val",
        "a\"b\"c",
        "x+y",
        "",
        "   ",
        "\\",
        "{}[]",
        "canary*",
        "\"canary\" OR",
    ];
    for query in nasty {
        s.search_memories(p, query, None, 5).unwrap_or_else(|e| panic!("{query:?}: {e:#}"));
        s.find_memories(p, query, Some(MemoryKind::Fact), 5).unwrap_or_else(|e| panic!("{query:?}: {e:#}"));
    }
    assert!(s.find_memories(p, "", None, 5).unwrap().is_empty());
    assert_eq!(
        s.find_memories(p, "\u{1F680} canary", None, 5).unwrap().len(),
        1,
        "the emoji is only a separator"
    );
}

/// Plurals, accents, identifiers: both sides of the index are read the same way.
#[test]
fn plurals_accents_and_identifiers_are_found() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    s.add_memory(
        p,
        &draft("Políticas de caché", "las políticas viven en src/cache/policy.rs"),
        false,
        &by("a"),
    )
    .unwrap();
    s.add_memory(
        p,
        &draft("Use camelCase", "the fetchUserProfile helper is in the api module"),
        false,
        &by("a"),
    )
    .unwrap();
    s.add_memory(p, &draft("Snake", "run it with snake_case_names only"), false, &by("a")).unwrap();
    for query in ["politica", "POLÍTICAS", "cache", "policy", "src/cache", "rs"] {
        assert_eq!(s.find_memories(p, query, None, 5).unwrap().len(), 1, "query {query:?}");
    }
    // Fewer than five strict hits: the fill adds the ones that any keyword finds.
    for query in ["fetch user profile", "fetchUserProfile", "user_profile", "camel case", "fetchuserprofile"]
    {
        let found = s.find_memories(p, query, None, 5).unwrap();
        assert_eq!(found.first().map(|m| m.draft.title.as_str()), Some("Use camelCase"), "query {query:?}");
    }
    let snake = s.search_memories(p, "snake case", None, 5).unwrap();
    assert_eq!((snake.strict, snake.memories[0].draft.title.as_str()), (1, "Snake"));
}

#[test]
fn memory_counts_are_only_for_projects_with_something() {
    let (_dir, s) = store();
    let (a, b) = (project(&s, "alpha"), project(&s, "beta"));
    let before = s.memory_counts().unwrap();
    assert!(before.is_empty());
    s.add_memory(a, &draft("Uno", "x"), false, &by("a")).unwrap();
    let after_add = s.memory_counts().unwrap();
    s.propose(b, &draft("Dos", "x"), &by("a")).unwrap();
    let counts = s.memory_counts().unwrap();
    assert_eq!(
        counts.iter().map(|c| (c.project, c.memories, c.pending)).collect::<Vec<_>>(),
        [(a, 1, 0), (b, 0, 1)]
    );
    assert_eq!(after_add[0].revision, 1, "one change so far");
    let before_pin = counts[0].revision;
    s.pin_memory(a, s.memories(a, None).unwrap()[0].id, true).unwrap();
    assert!(s.memory_counts().unwrap()[0].revision > before_pin, "any change moves the revision");
}

#[test]
fn memory_jobs_wait_until_they_are_deleted() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let plan = PlanRef { plan: "plan-x".into(), stage: Some("A1".into()) };
    let one = s.add_memory_job(p, None, Some(&plan), "la transcripción", None).unwrap();
    let two = s.add_memory_job(p, None, None, "otra", None).unwrap();
    let jobs = s.memory_jobs().unwrap();
    assert_eq!(jobs.iter().map(|j| j.id).collect::<Vec<_>>(), [one, two]);
    assert_eq!((jobs[0].plan.clone(), jobs[0].text.as_str()), (Some(plan), "la transcripción"));
    assert_eq!(s.attempt_memory_job(one).unwrap(), 1);
    assert_eq!(s.attempt_memory_job(one).unwrap(), 2);
    assert_eq!(s.memory_jobs().unwrap()[0].attempts, 2);
    s.delete_memory_job(one).unwrap();
    s.delete_memory_job(one).unwrap();
    assert_eq!(s.memory_jobs().unwrap().len(), 1);
    fails(s.attempt_memory_job(one), &format!("there is no memory job {one}"));
    fails(s.add_memory_job(99, None, None, "x", None), "there is no project");
}

/// Writes from many threads at once, with searches in between, lose nothing.
#[test]
fn concurrent_saves_and_searches_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(Store::open(&dir.path().join("bc.db")).unwrap());
    let p = project(&s, "alpha");
    std::thread::scope(|scope| {
        for w in 0..6 {
            let s = Arc::clone(&s);
            scope.spawn(move || {
                for i in 0..8 {
                    let title = format!("Concurrente {}{}", (b'a' + w) as char, (b'a' + i) as char);
                    s.add_memory(p, &draft(&title, "contenido concurrente"), false, &by("a")).unwrap();
                    s.find_memories(p, "concurrente", None, 5).unwrap();
                    s.memories(p, None).unwrap();
                    s.add_memory_job(p, None, None, "x", None).unwrap();
                }
            });
        }
    });
    assert_eq!(s.memories(p, None).unwrap().len(), 48);
    assert_eq!(s.memory_jobs().unwrap().len(), 48);
    assert_eq!(s.memory_counts().unwrap()[0].revision, 48, "one change per save; none lost");
}

/// The memory is on disk: reopened, it is the same, and still searchable.
#[test]
fn reopening_keeps_the_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bc.db");
    let (p, m) = {
        let s = Store::open(&path).unwrap();
        let p = project(&s, "alpha");
        let m = s.add_memory(p, &topic(draft("Duradero", "sobrevive"), "k"), true, &by("a")).unwrap();
        s.add_memory(p, &draft("Pendiente", "x"), false, &by("a")).unwrap();
        s.propose(p, &draft("Propuesta", "y"), &by("a")).unwrap();
        (p, m)
    };
    let s = Store::open(&path).unwrap();
    assert_eq!(s.memory(p, m.id).unwrap(), Some(m.clone()));
    assert_eq!(s.find_memories(p, "sobrevive", None, 5).unwrap(), [m]);
    assert_eq!(s.proposals(p).unwrap().len(), 1);
    assert_eq!(s.memory_counts().unwrap()[0].memories, 2);
}

/// Every table of a version 4 database keeps its rows when it is updated, and the
/// memory tables start empty and work.
#[test]
fn a_version_four_database_keeps_every_row() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bc.db");
    let old = Store { conn: parking_lot::Mutex::new(db::open(&path, &MIGRATIONS[..4]).unwrap()) };
    let p = old.create_project("p", &[FolderSpec { path: "/a".into(), alias: None, repo: None }]).unwrap();
    let session = Session {
        id: "s1".into(),
        project: p.id,
        folder: p.folders[0].id,
        kind: SessionKind::Claude,
        name: Some("fix".into()),
        title: None,
        cwd: "/a".into(),
        status: SessionStatus::Interrupted,
        claude_id: Some("c-1".into()),
        plan: None,
        usage: Usage::default(),
        started_at: 10,
        ended_at: None,
        live: Live::default(),
    };
    old.save_session(&session).unwrap();
    old.add_agent(
        &Agent {
            id: "run".into(),
            project: p.id,
            session: Some("s1".into()),
            plan: None,
            role: "review".into(),
            title: "look".into(),
            cwd: "/a".into(),
            backend: "codex".into(),
            model: Some("m".into()),
            effort: None,
            status: AgentStatus::Running,
            doing: None,
            used_model: None,
            usage: Usage::default(),
            started_at: 1,
            ended_at: None,
            stalled_at: None,
            background: vec![],
            waits: false,
        },
        "brief",
    )
    .unwrap();
    old.add_event(Some(p.id), Some("s1"), "tick", &json!(1)).unwrap();
    old.set_setting("k", Some(&json!(2))).unwrap();
    let tables = user_tables(&old.conn.lock());
    let before: Vec<(String, i64)> = tables.iter().map(|t| (t.clone(), count(&old.conn.lock(), t))).collect();
    drop(old);

    let s = Store::open(&path).unwrap();
    assert!(home.path().join("bc.db.v4.bak").exists(), "a backup of version 4 is kept");
    let after: Vec<(String, i64)> =
        before.iter().map(|(t, _)| (t.clone(), count(&s.conn.lock(), t))).collect();
    assert_eq!(after, before, "every row of every table is still there");
    assert_eq!(s.projects().unwrap(), std::slice::from_ref(&p));
    assert_eq!(s.setting("k").unwrap(), Some(json!(2)));
    assert_eq!(s.agents(9).unwrap().len(), 1);

    assert!(s.memories(p.id, None).unwrap().is_empty());
    let m = s.add_memory(p.id, &draft("Nueva", "después de migrar"), false, &by("a")).unwrap();
    assert_eq!(s.find_memories(p.id, "migrar", None, 5).unwrap(), [m]);
}

fn user_tables(conn: &Connection) -> Vec<String> {
    let mut query = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap();
    query.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |r| r.get(0)).unwrap()
}

/// A search for a memory that was saved with a secret keeps no secret.
#[test]
fn stored_text_is_what_the_core_sent() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let m = s.add_memory(p, &draft("Credenciales", "[REDACTED] en el repo"), false, &by("a")).unwrap();
    assert!(s.find_memories(p, "hunter2", None, 5).unwrap().is_empty());
    assert_eq!(m.draft.content, "[REDACTED] en el repo", "the store keeps what it is given");
}

fn session_row(s: &Store, p: ProjectId, id: &str) {
    let session = Session {
        id: id.into(),
        project: p,
        folder: s.project(p).unwrap().folders[0].id,
        kind: SessionKind::Claude,
        name: None,
        title: None,
        cwd: "/w".into(),
        status: SessionStatus::Ended { code: 0 },
        claude_id: None,
        plan: None,
        usage: Usage::default(),
        started_at: 1,
        ended_at: Some(2),
        live: Live::default(),
    };
    s.save_session(&session).unwrap();
}

#[test]
fn a_job_marks_its_session_read_up_to_its_until() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    session_row(&s, p, "s1");
    assert_eq!(s.remembered_until("s1").unwrap(), None);
    s.add_memory_job(p, Some("s1"), None, "texto", Some("2026-12-23T10:00")).unwrap();
    assert_eq!(s.remembered_until("s1").unwrap().as_deref(), Some("2026-12-23T10:00"));
    // Saving the session again keeps how far it was read.
    session_row(&s, p, "s1");
    assert_eq!(s.remembered_until("s1").unwrap().as_deref(), Some("2026-12-23T10:00"));
    assert_eq!(s.remembered_until("nope").unwrap(), None);
    // Without a session or an until, nothing is marked.
    s.add_memory_job(p, None, None, "otro", Some("2027")).unwrap();
    assert_eq!(s.remembered_until("s1").unwrap().as_deref(), Some("2026-12-23T10:00"));
}

#[test]
fn clearing_jobs_forgets_them_all() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    s.add_memory_job(p, None, None, "a", None).unwrap();
    s.add_memory_job(p, None, None, "b", None).unwrap();
    assert_eq!(s.clear_memory_jobs().unwrap(), 2);
    assert!(s.memory_jobs().unwrap().is_empty());
}

#[test]
fn events_of_a_kind_prefix_are_listed_newest_first() {
    let (_dir, s) = store();
    let (a, b) = (project(&s, "alpha"), project(&s, "beta"));
    s.add_event(Some(a), None, "memory.saved", &json!({"n": 1})).unwrap();
    s.add_event(Some(a), None, "agent.started", &json!({})).unwrap();
    s.add_event(Some(a), None, "memory.recalled", &json!({"n": 2})).unwrap();
    s.add_event(Some(b), None, "memory.saved", &json!({})).unwrap();
    let got = s.events_like(a, "memory.", 10).unwrap();
    assert_eq!(got.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["memory.recalled", "memory.saved"]);
    assert_eq!(got[0].data, json!({"n": 2}));
    assert_eq!(s.events_like(a, "memory.", 1).unwrap().len(), 1);
}

#[test]
fn a_memory_is_found_by_its_keywords_and_keeps_them() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let with = |title: &str, keywords: &str| {
        clean_draft(MemoryDraft { keywords: keywords.into(), ..draft(title, "x") }).unwrap()
    };
    let m = s.add_memory(p, &with("Montos en centavos", "facturación prices"), false, &by("a")).unwrap();
    assert_eq!(m.draft.keywords, "facturación prices");
    for query in ["facturacion", "price"] {
        assert_eq!(s.find_memories(p, query, None, 5).unwrap(), std::slice::from_ref(&m), "{query}");
    }
    let edited = s.edit_memory(p, m.id, &with("Montos en centavos", "billing"), "b").unwrap();
    assert_eq!((edited.revision, &*edited.draft.keywords), (2, "billing"));
    assert!(s.find_memories(p, "price", None, 5).unwrap().is_empty());
    let revisions = s.memory_revisions(p, m.id).unwrap();
    let said: Vec<_> = revisions.iter().map(|r| &*r.draft.keywords).collect();
    assert_eq!(said, ["facturación prices", "billing"]);

    let id = proposal_id(s.propose(p, &with("Canary", "rollout"), &by("a")).unwrap());
    s.edit_proposal(p, id, &with("Canary", "rollout gradual")).unwrap();
    assert_eq!(s.proposal(p, id).unwrap().unwrap().draft.keywords, "rollout gradual");
    s.approve(p, &[id]).unwrap();
    assert_eq!(titles(&s.find_memories(p, "gradual", None, 5).unwrap()), ["Canary"]);
}

#[test]
fn what_was_saved_before_the_keywords_has_none() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bc.db");
    let old = db::open(&path, &MIGRATIONS[..6]).unwrap();
    old.execute_batch(
        "PRAGMA foreign_keys = OFF;
         INSERT INTO memories (project, kind, title, title_key, content, author, source, created_at, updated_at)
         VALUES (1, 'fact', 'Canary', 'canary', 'x', 'a', 'user', 1, 2);",
    )
    .unwrap();
    drop(old);
    let s = Store::open(&path).unwrap();
    let kept = &s.memories(1, None).unwrap()[0];
    assert_eq!((&*kept.draft.title, kept.updated_at, &*kept.draft.keywords), ("Canary", 2, ""));
}

#[test]
fn a_long_request_is_searched_by_its_sentences() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let add = |project, title: &str, content: &str| {
        s.add_memory(project, &draft(title, content), false, &by("a")).unwrap()
    };
    add(p, "Montos en centavos", "Los importes se guardan como int64.");
    add(p, "Canary del 5 por ciento", "Cada release pasa primero por ahí.");
    for i in 0..5 {
        add(p, &format!("Pantalla {i}"), "El texto del botón.");
    }
    add(project(&s, "beta"), "Importes en centavos", "de otro proyecto");
    let find = |request: &str, limit| s.search_phrases(p, &phrases(request), None, limit).unwrap();
    let request = "Cambiá el color del menú y agregá una prueba. El release sale con canary mañana. \
                   Los importes en centavos no se tocan. Contame qué cambiaste.";
    assert_eq!(titles(&find(request, 8)), ["Montos en centavos", "Canary del 5 por ciento"]);
    assert_eq!(titles(&find(request, 1)), ["Montos en centavos"], "the best one first");
    let nothing = "Cambiá el color del menú lateral. Agregá una prueba nueva. Contame qué cambiaste.";
    assert!(find(nothing, 8).is_empty(), "nothing is better than anything");
    let fact = s.search_phrases(p, &phrases(request), Some(MemoryKind::Gotcha), 8).unwrap();
    assert!(fact.is_empty(), "only of the kind");
}

#[test]
fn keywords_are_filled_only_where_there_are_none() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let bare = s.add_memory(p, &draft("Montos en centavos", "int64"), false, &by("a")).unwrap();
    let own = MemoryDraft { keywords: "propias".into(), ..draft("Canary", "x") };
    let own = s.add_memory(p, &own, false, &by("a")).unwrap();
    let words = |memory, keywords: &str| MemoryKeywords { memory, keywords: keywords.into() };
    let filled = s.fill_keywords(p, &[words(bare.id, "money"), words(own.id, "rollout")]).unwrap();
    let draft = MemoryDraft { keywords: "money".into(), ..bare.draft.clone() };
    assert_eq!(filled, [Memory { draft, ..bare.clone() }], "nothing else changes");
    assert_eq!(titles(&s.find_memories(p, "money", None, 5).unwrap()), ["Montos en centavos"]);
    assert!(s.find_memories(p, "rollout", None, 5).unwrap().is_empty());
    let revisions = s.memory_revisions(p, bare.id).unwrap();
    assert_eq!((revisions.len(), &*revisions[0].draft.keywords), (1, "money"));
    let other = project(&s, "beta");
    fails(s.fill_keywords(other, &[words(bare.id, "x")]), "there is no memory");
}

/// Updating an older database keeps its memories, and leaves their files to
/// be noted.
#[test]
fn memories_of_a_version_seven_database_do_not_change() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("bc.db");
    let old = db::open(&path, &MIGRATIONS[..7]).unwrap();
    old.execute_batch(
        "INSERT INTO projects (id, name, name_key, created_at) VALUES (1, 'p', 'p', 1);
         INSERT INTO memories (project, kind, title, title_key, content, topic, pinned, revision, author, source,
                               created_at, updated_at, keywords)
         VALUES (1, 'gotcha', 'Canary', 'canary', 'See a.rs', 'deploy', 1, 3, 'a', 'scan', 1, 2, 'rollout');
         INSERT INTO memory_revisions (memory, revision, kind, title, content, author, at)
         VALUES (1, 3, 'gotcha', 'Canary', 'See a.rs', 'a', 2);",
    )
    .unwrap();
    drop(old);
    let s = Store::open(&path).unwrap();
    let kept = s.memories(1, None).unwrap();
    let draft = MemoryDraft {
        kind: MemoryKind::Gotcha,
        topic: Some("deploy".into()),
        keywords: "rollout".into(),
        ..draft("Canary", "See a.rs")
    };
    let by = Provenance { source: MemorySource::Scan, ..by("a") };
    assert_eq!(
        kept,
        [Memory {
            id: 1,
            project: 1,
            draft,
            pinned: true,
            by,
            created_at: 1,
            updated_at: 2,
            revision: 3,
            trust: Trust::default()
        }]
    );
    assert_eq!(s.memory_revisions(1, 1).unwrap().len(), 1);
    assert_eq!(s.memories_without_files(None).unwrap(), kept);
    let since = s.memory_uses(1).unwrap()[&1].since;
    assert!(now() - since < 60_000, "nobody counted its uses before: {since}");
}

#[test]
fn the_files_of_a_memory_are_noted_until_it_says_something_else() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let folder = s.project(p).unwrap().folders[0].id;
    let file = |hash: &str| MemoryFile { folder, path: "a.rs".into(), hash: hash.into() };
    let m = s.add_memory(p, &topic(draft("Canary", "See a.rs"), "deploy"), false, &by("a")).unwrap();
    let waiting = |s: &Store| s.memories_without_files(Some(p)).unwrap().len();
    assert_eq!(waiting(&s), 1);
    s.note_memory_files(&m, &[file("1")]).unwrap();
    assert_eq!((waiting(&s), s.memory_files(m.id).unwrap()), (0, vec![file("1")]));

    // Its keywords say nothing about them.
    let words = MemoryDraft { keywords: "rollout".into(), ..m.draft.clone() };
    let m = s.edit_memory(p, m.id, &words, "a").unwrap();
    assert_eq!((waiting(&s), s.memory_files(m.id).unwrap()), (0, vec![file("1")]));

    let edited = s.edit_memory(p, m.id, &MemoryDraft { content: "See b.rs".into(), ..words }, "a").unwrap();
    assert_eq!((waiting(&s), s.memory_files(m.id).unwrap()), (1, vec![]));
    s.note_memory_files(&m, &[file("2")]).unwrap();
    assert_eq!(waiting(&s), 1, "that was about what it said before");
    s.confirm_memory(&edited, &[file("2")]).unwrap();
    assert_eq!(s.memory_files(m.id).unwrap(), [file("2")]);

    // Another one with its topic takes its place.
    s.add_memory(p, &topic(draft("Canary 2", "x"), "deploy"), false, &by("a")).unwrap();
    assert_eq!((waiting(&s), s.memory_files(m.id).unwrap()), (1, vec![]));
}

#[test]
fn a_replaced_memory_is_only_in_the_history_of_the_new_one() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let propose = |d: &MemoryDraft| proposal_id(s.propose(p, d, &by("review")).unwrap());
    let old = s.add_memory(p, &draft("Sesiones de 24 horas", "redis"), true, &by("you")).unwrap();
    s.edit_memory(p, old.id, &draft("Sesiones de 24 horas", "en redis"), "you").unwrap();
    let id = propose(&draft("Sesiones de 12 horas", "redis"));
    let new = s.approve_replacing(p, id, old.id).unwrap();
    assert!(new.id != old.id && new.pinned, "it takes its place: {new:?}");
    assert_eq!(s.memory(p, old.id).unwrap(), None);
    assert_eq!(s.replacement(p, old.id).unwrap(), Some(new.id));
    assert_eq!(s.memories(p, None).unwrap(), std::slice::from_ref(&new));
    assert_eq!(titles(&s.find_memories(p, "redis", None, 5).unwrap()), ["Sesiones de 12 horas"]);
    assert!(s.proposals(p).unwrap().is_empty());
    fails(s.approve_replacing(p, id, new.id), "already approved");

    // The one that replaces the replacement knows all of them.
    let last = s.approve_replacing(p, propose(&draft("Sesiones de 6 horas", "redis")), new.id).unwrap();
    let history = s.memory_revisions(p, last.id).unwrap();
    let said: Vec<_> = history.iter().map(|r| (r.replaced, r.revision)).collect();
    assert_eq!(said, [(Some(old.id), 1), (Some(old.id), 2), (Some(new.id), 1), (None, 1)]);
}

#[test]
fn replacing_what_cannot_be_replaced_saves_nothing() {
    let (_dir, s) = store();
    let (p, other) = (project(&s, "alpha"), project(&s, "beta"));
    let theirs = s.add_memory(other, &draft("De beta", "x"), false, &by("you")).unwrap();
    let id = proposal_id(s.propose(p, &draft("Nueva", "y"), &by("a")).unwrap());
    fails(s.approve_replacing(p, id, theirs.id), "there is no memory");
    assert_eq!((s.memories(p, None).unwrap().len(), s.proposals(p).unwrap().len()), (0, 1));
}

#[test]
fn replacing_the_memory_with_its_topic_is_its_next_revision() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let old = s.add_memory(p, &topic(draft("Sesiones", "24"), "auth"), false, &by("you")).unwrap();
    let id = proposal_id(s.propose(p, &topic(draft("Sesión", "12"), "auth"), &by("a")).unwrap());
    let new = s.approve_replacing(p, id, old.id).unwrap();
    assert_eq!((new.id, new.revision, &*new.draft.content), (old.id, 2, "12"));
    assert_eq!(s.memories(p, None).unwrap(), [new]);
}

#[test]
fn the_uses_of_a_memory_are_counted_while_they_are_kept() {
    let (_dir, s) = store();
    let p = project(&s, "alpha");
    let add = |title| s.add_memory(p, &draft(title, "x"), false, &by("a")).unwrap();
    let (used, other) = (add("Usada"), add("Otra"));
    s.add_memory_uses(&[used.id], MemoryUse::Shown).unwrap();
    s.add_memory_uses(&[used.id], MemoryUse::Shown).unwrap();
    s.add_memory_uses(&[other.id], MemoryUse::Opened).unwrap();
    let uses = s.memory_uses(p).unwrap();
    assert_eq!((uses[&used.id].shown, uses[&used.id].last.is_some()), (2, true));
    assert_eq!(uses[&other.id], MemoryUses { shown: 0, last: None, since: other.created_at });
    s.prune_memory_uses(now() + 1).unwrap();
    assert_eq!(s.memory_uses(p).unwrap()[&used.id].shown, 0);
}
