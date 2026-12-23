//! How well the memory search finds what was asked, on a small labelled set
//! written for this test: not comparable with the numbers of engram, whose
//! corpus and queries are different.
//!
//! Run it with `cargo test -p bc-store search_quality -- --nocapture` to see the table.

use std::collections::{BTreeMap, HashMap};

use bc_domain::memory::{WEAK_BELOW, clean_draft, is_weak};
use bc_proto::{MemoryDraft, MemoryKind, ProjectId, Provenance};
use bc_store::{FolderSpec, Store};
use rusqlite::Connection;
use serde::Deserialize;

const MEMORIES: &str = include_str!("search/memories.json");
const QUERIES: &str = include_str!("search/queries.json");

/// How many results count as found.
const TOP: usize = 5;

#[derive(Deserialize)]
struct Entry {
    key: String,
    project: String,
    kind: String,
    title: String,
    content: String,
}

#[derive(Deserialize)]
struct Query {
    project: String,
    category: String,
    query: String,
    relevant: Vec<String>,
}

/// What one query got: the keys of the top results, and the strict hits (ours).
struct Answer {
    top: Vec<String>,
    strict: Option<usize>,
}

fn kind(name: &str) -> MemoryKind {
    match name {
        "decision" => MemoryKind::Decision,
        "convention" => MemoryKind::Convention,
        "gotcha" => MemoryKind::Gotcha,
        _ => MemoryKind::Fact,
    }
}

/// Our search: the store's, with its strict hits.
fn ours(store: &Store, project: ProjectId, query: &str, keys: &HashMap<i64, String>) -> Answer {
    let found = store.search_memories(project, query, None, TOP).unwrap();
    for m in &found.memories {
        assert_eq!(m.project, project, "{query:?} found a memory of another project");
    }
    Answer { top: found.memories.iter().map(|m| keys[&m.id].clone()).collect(), strict: Some(found.strict) }
}

/// Plain FTS5: the default unicode61 tokenizer over title, topic and content;
/// all words first, then any word if fewer than `TOP` match.
fn plain(index: &Connection, project: &str, query: &str, keys: &[String]) -> Answer {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\""))
        .collect();
    let run = |expr: &str| -> Vec<String> {
        let mut query = index
            .prepare(
                "SELECT rowid FROM plain WHERE plain MATCH ?1 AND project = ?2 ORDER BY bm25(plain) LIMIT ?3",
            )
            .unwrap();
        let rows = query
            .query_map((expr, project, TOP as i64), |r| r.get::<_, i64>(0))
            .unwrap()
            .map(Result::unwrap)
            .map(|rowid| keys[rowid as usize - 1].clone());
        rows.collect()
    };
    if words.is_empty() {
        return Answer { top: vec![], strict: None };
    }
    let mut top = run(&words.join(" AND "));
    if top.len() < TOP {
        for key in run(&words.join(" OR ")) {
            if top.len() < TOP && !top.contains(&key) {
                top.push(key);
            }
        }
    }
    Answer { top, strict: None }
}

fn recall(relevant: &[String], top: &[String]) -> f64 {
    let found = relevant.iter().filter(|r| top.contains(r)).count();
    found as f64 / relevant.len() as f64
}

fn reciprocal_rank(relevant: &[String], top: &[String]) -> f64 {
    top.iter().position(|k| relevant.contains(k)).map_or(0.0, |i| 1.0 / (i as f64 + 1.0))
}

#[derive(Default)]
struct Totals {
    n: usize,
    recall: f64,
    mrr: f64,
    weak: usize,
}

impl Totals {
    fn add(&mut self, recall: f64, mrr: f64) {
        self.n += 1;
        self.recall += recall;
        self.mrr += mrr;
    }
}

#[test]
fn search_quality() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("bc.db")).unwrap();
    let entries: Vec<Entry> = serde_json::from_str(MEMORIES).unwrap();
    let queries: Vec<Query> = serde_json::from_str(QUERIES).unwrap();
    assert!(entries.len() >= 100, "about 100 memories");
    assert!(queries.iter().filter(|q| !q.relevant.is_empty()).count() >= 40, "about 40 labelled queries");
    assert!(queries.iter().filter(|q| q.relevant.is_empty()).count() == 10, "10 without an answer");

    let mut projects: BTreeMap<String, ProjectId> = BTreeMap::new();
    for entry in &entries {
        if !projects.contains_key(&entry.project) {
            let folder =
                FolderSpec { path: format!("/fixture/{}", entry.project).into(), alias: None, repo: None };
            let id = store.create_project(&entry.project, &[folder]).unwrap().id;
            projects.insert(entry.project.clone(), id);
        }
    }

    // The plain index holds the same memories, under the same positions.
    let index = Connection::open_in_memory().unwrap();
    index
        .execute_batch(
            "CREATE VIRTUAL TABLE plain USING fts5 (project UNINDEXED, title, topic, content,
             tokenize = 'unicode61 remove_diacritics 2')",
        )
        .unwrap();
    let mut keys_by_id: HashMap<i64, String> = HashMap::new();
    let mut keys_by_position: Vec<String> = vec![];
    for (position, entry) in entries.iter().enumerate() {
        let project = projects[&entry.project];
        let draft = clean_draft(MemoryDraft {
            kind: kind(&entry.kind),
            title: entry.title.clone(),
            content: entry.content.clone(),
            ..Default::default()
        })
        .unwrap();
        let memory = store.add_memory(project, &draft, false, &Provenance::default()).unwrap();
        keys_by_id.insert(memory.id, entry.key.clone());
        keys_by_position.push(entry.key.clone());
        index
            .execute(
                "INSERT INTO plain (rowid, project, title, topic, content) VALUES (?1, ?2, ?3, '', ?4)",
                (position as i64 + 1, &entry.project, &entry.title, &entry.content),
            )
            .unwrap();
    }

    let mut by_category: BTreeMap<&str, Totals> = BTreeMap::new();
    let mut plain_by_category: BTreeMap<&str, Totals> = BTreeMap::new();
    let mut cross_project = 0;
    for query in &queries {
        let project = projects[&query.project];
        let ours = ours(&store, project, &query.query, &keys_by_id);
        let theirs = plain(&index, &query.project, &query.query, &keys_by_position);
        if query.relevant.is_empty() {
            let totals = by_category.entry(&query.category).or_default();
            totals.weak += usize::from(ours.strict.is_some_and(is_weak));
            totals.n += 1;
            plain_by_category.entry(&query.category).or_default().n += 1;
            continue;
        }
        let relevant = &query.relevant;
        by_category
            .entry(&query.category)
            .or_default()
            .add(recall(relevant, &ours.top), reciprocal_rank(relevant, &ours.top));
        plain_by_category
            .entry(&query.category)
            .or_default()
            .add(recall(relevant, &theirs.top), reciprocal_rank(relevant, &theirs.top));
        if ours.strict.is_some_and(is_weak) {
            by_category.entry(&query.category).or_default().weak += 1;
        }
        cross_project += ours.top.iter().filter(|k| !keys_by_project(&entries, k, &query.project)).count();
    }
    assert_eq!(cross_project, 0, "nothing of another project appears");

    println!("\nmemory search, {} memories in 3 projects, top {TOP}", entries.len());
    println!("not comparable with engram: another corpus, other queries\n");
    println!(
        "{:<12} {:>3}  {:>8} {:>8}  {:>8} {:>8}  {:>6}",
        "category", "n", "ours R@5", "ours MRR", "plain R@5", "plain MRR", "weak"
    );
    for category in ["direct", "no_accent", "identifier", "paraphrase", "cross_lang", "none"] {
        let ours = &by_category[category];
        let plain = &plain_by_category[category];
        if category == "none" {
            println!(
                "{:<12} {:>3}  {:>8} {:>8}  {:>8} {:>8}  {:>6}",
                category,
                ours.n,
                "-",
                "-",
                "-",
                "-",
                format!("{}/{}", ours.weak, ours.n)
            );
            continue;
        }
        let n = ours.n as f64;
        println!(
            "{:<12} {:>3}  {:>8.2} {:>8.2}  {:>8.2} {:>8.2}  {:>6}",
            category,
            ours.n,
            ours.recall / n,
            ours.mrr / n,
            plain.recall / plain.n as f64,
            plain.mrr / plain.n as f64,
            format!("{}/{}", ours.weak, ours.n),
        );
    }
    println!("\nweak = strict search with fewer than {WEAK_BELOW} hits: the model step would run");

    // Floors, set before the results were looked at.
    for (category, floor) in [("direct", 0.9), ("no_accent", 0.85), ("identifier", 0.8)] {
        let t = &by_category[category];
        let recall = t.recall / t.n as f64;
        assert!(recall >= floor, "{category}: recall@5 {recall:.2} is under {floor}");
    }
}

fn keys_by_project(entries: &[Entry], key: &str, project: &str) -> bool {
    entries.iter().any(|e| e.key == key && e.project == project)
}

/// The kinds of the fixture are the names the store writes.
#[test]
fn fixture_kinds_are_known() {
    let entries: Vec<Entry> = serde_json::from_str(MEMORIES).unwrap();
    for e in &entries {
        assert!(["decision", "convention", "gotcha", "fact"].contains(&e.kind.as_str()), "{}", e.key);
    }
}
