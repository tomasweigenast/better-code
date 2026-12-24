//! How well the memory search finds what was asked, on a small labelled set
//! written for this test: the numbers are only comparable with runs on the
//! same corpus.
//!
//! Run it with `cargo test -p bc-store search_quality -- --nocapture` to see the table.

use std::collections::{BTreeMap, HashMap};

use bc_domain::memory::{CONTEXT_RESULTS, Similar, WEAK_BELOW, clean_draft, is_weak, merged, phrases};
use bc_proto::{Memory, MemoryDraft, MemoryKind, ProjectId, Provenance};
use bc_store::{FolderSpec, Store};
use rusqlite::Connection;
use serde::Deserialize;

const MEMORIES: &str = include_str!("search/memories.json");
const QUERIES: &str = include_str!("search/queries.json");
/// Requests as somebody writes them to an agent. They were written without
/// seeing the memories, and labelled before the search ran: don't choose the
/// values of the policy with them.
const LONG: &str = include_str!("search/long.json");
/// The keywords of each memory, written by a model that saw only its text.
const KEYWORDS: &str = include_str!("search/keywords.json");

/// New memories that repeat or contradict one of the corpus, and some that are
/// about nothing in it. They were written after reading the corpus.
const SIMILAR: &str = include_str!("search/similar.json");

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

/// A store with the memories of the corpus, the project of each name and the
/// key of each memory.
struct Corpus {
    _dir: tempfile::TempDir,
    store: Store,
    projects: BTreeMap<String, ProjectId>,
    keys: HashMap<i64, String>,
}

impl Corpus {
    fn new(entries: &[Entry], with_keywords: bool) -> Self {
        let keywords: HashMap<String, String> = serde_json::from_str(KEYWORDS).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("bc.db")).unwrap();
        let mut projects: BTreeMap<String, ProjectId> = BTreeMap::new();
        let mut keys = HashMap::new();
        for entry in entries {
            let project = *projects.entry(entry.project.clone()).or_insert_with(|| {
                let path = format!("/fixture/{}", entry.project).into();
                store
                    .create_project(&entry.project, &[FolderSpec { path, alias: None, repo: None }])
                    .unwrap()
                    .id
            });
            let draft = clean_draft(MemoryDraft {
                kind: kind(&entry.kind),
                title: entry.title.clone(),
                content: entry.content.clone(),
                keywords: if with_keywords { keywords[&entry.key].clone() } else { String::new() },
                ..Default::default()
            })
            .unwrap();
            let memory = store.add_memory(project, &draft, false, &Provenance::default()).unwrap();
            keys.insert(memory.id, entry.key.clone());
        }
        Self { _dir: dir, store, projects, keys }
    }

    /// The recall of the short queries, by category.
    fn short(&self, queries: &[Query]) -> BTreeMap<String, f64> {
        let mut totals: BTreeMap<String, Totals> = BTreeMap::new();
        for query in queries.iter().filter(|q| !q.relevant.is_empty()) {
            let top = ours(&self.store, self.projects[&query.project], &query.query, &self.keys).top;
            totals.entry(query.category.clone()).or_default().add(recall(&query.relevant, &top), 0.0);
        }
        totals.into_iter().map(|(category, t)| (category, t.recall / t.n as f64)).collect()
    }

    /// The recall of the requests that have an answer, and how many memories
    /// each kind of request brings.
    fn long(&self, queries: &[Query], find: impl Fn(&Self, ProjectId, &str) -> Vec<Memory>) -> Long {
        let mut long = Long::default();
        for query in queries {
            let found = find(self, self.projects[&query.project], &query.query);
            let top: Vec<String> = found.iter().map(|m| self.keys[&m.id].clone()).collect();
            if query.relevant.is_empty() {
                long.none.add(0.0, top.len() as f64);
            } else {
                let recall = recall(&query.relevant, &top);
                if recall < 1.0 {
                    long.missed.push(format!("{:?} -> {top:?}", query.relevant));
                }
                long.some.add(recall, top.len() as f64);
            }
        }
        long
    }
}

/// `mrr` has how many memories came, here.
#[derive(Default)]
struct Long {
    some: Totals,
    none: Totals,
    missed: Vec<String>,
}

impl Long {
    fn recall(&self) -> f64 {
        self.some.recall / self.some.n as f64
    }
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

#[test]
fn long_requests_find_their_memories() {
    let entries: Vec<Entry> = serde_json::from_str(MEMORIES).unwrap();
    let queries: Vec<Query> = serde_json::from_str(LONG).unwrap();
    assert!(queries.iter().filter(|q| !q.relevant.is_empty()).count() >= 30);
    let whole = |c: &Corpus, project, query: &str| {
        c.store.search_memories(project, query, None, CONTEXT_RESULTS).unwrap().memories
    };
    let by_phrase = |c: &Corpus, project, query: &str| {
        c.store.search_phrases(project, &phrases(query), None, CONTEXT_RESULTS).unwrap()
    };
    // What a request gets when no model helps.
    let both = |c: &Corpus, project, query: &str| {
        merged(by_phrase(c, project, query), whole(c, project, query), CONTEXT_RESULTS)
    };
    let (bare, with) = (Corpus::new(&entries, false), Corpus::new(&entries, true));
    let (today, best) = (bare.long(&queries, whole), with.long(&queries, both));
    println!("\nlong requests, top {CONTEXT_RESULTS}: recall, memories that come, and with no answer");
    for (name, long) in [
        ("whole request", bare.long(&queries, whole)),
        ("sentences", bare.long(&queries, by_phrase)),
        ("whole request, keywords", with.long(&queries, whole)),
        ("sentences, keywords", with.long(&queries, by_phrase)),
        ("both", bare.long(&queries, both)),
        ("both, keywords", with.long(&queries, both)),
    ] {
        let mean = |t: &Totals| t.mrr / t.n as f64;
        println!("{name:<24} {:>5.2} {:>5.1} {:>5.1}", long.recall(), mean(&long.some), mean(&long.none));
    }
    for missed in &best.missed {
        println!("missed {missed}");
    }
    // Set before the results were looked at.
    assert!(best.recall() >= 0.75, "recall {:.2}", best.recall());
    assert!(best.recall() >= today.recall(), "worse than the whole request without keywords");
}

/// Keywords are for what the text does not say: they take nothing from the
/// searches that found it already.
#[test]
fn keywords_do_not_make_short_searches_worse() {
    let entries: Vec<Entry> = serde_json::from_str(MEMORIES).unwrap();
    let queries: Vec<Query> = serde_json::from_str(QUERIES).unwrap();
    let before = Corpus::new(&entries, false).short(&queries);
    let after = Corpus::new(&entries, true).short(&queries);
    println!("\nshort searches\nbefore {before:.2?}\nafter  {after:.2?}");
    for (category, before) in before {
        assert!(after[&category] >= before, "{category}: {} after {before}", after[&category]);
    }
}

#[derive(Deserialize)]
struct NewMemory {
    project: String,
    relevant: Vec<String>,
    title: String,
    content: String,
    keywords: String,
}

/// A proposal is shown next to what it repeats or contradicts, and seldom next
/// to anything else.
#[test]
fn proposals_find_the_memories_about_the_same() {
    let entries: Vec<Entry> = serde_json::from_str(MEMORIES).unwrap();
    let new: Vec<NewMemory> = serde_json::from_str(SIMILAR).unwrap();
    println!("\nsimilar memories: recall, others that come, and those that come if there is none");
    for (name, with_keywords, floor) in [("no keywords", false, 0.85), ("keywords", true, 0.95)] {
        let corpus = Corpus::new(&entries, with_keywords);
        let saved: BTreeMap<_, _> = corpus
            .projects
            .iter()
            .map(|(name, id)| (name, corpus.store.memories(*id, None).unwrap()))
            .collect();
        let (mut some, mut others, mut none) = (Totals::default(), 0, 0);
        for NewMemory { project, relevant, title, content, keywords } in &new {
            let keywords = if with_keywords { keywords.clone() } else { String::new() };
            let draft = MemoryDraft {
                title: title.clone(),
                content: content.clone(),
                keywords,
                ..Default::default()
            };
            let found = Similar::new(&saved[project]).to(&draft);
            let found: Vec<_> = found.iter().map(|memory| corpus.keys[&memory.id].clone()).collect();
            if relevant.is_empty() {
                none += found.len();
                continue;
            }
            // One of them is enough to notice it.
            some.add(f64::from(found.iter().any(|key| relevant.contains(key))), 0.0);
            others += found.iter().filter(|key| !relevant.contains(key)).count();
        }
        let recall = some.recall / some.n as f64;
        println!("{name:<12} {recall:.2} {others} in {} and {none} in {}", some.n, new.len() - some.n);
        assert!(recall >= floor, "{name}: {recall:.2}");
        assert!(others + none <= new.len() / 10, "{name}: {others} and {none} that are something else");
    }
}
