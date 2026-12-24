//! The pure steps of the model that picks memories: which view of the project
//! it reads, the numbered lines it reads them from, and what its answer means.
//! The prompts are not here; they live with the agents.

use anyhow::{Context, Result, bail};
use bc_proto::Memory;
use serde_json::Value;

use super::draft::kind_name;
use super::policy::{CANDIDATE_CHARS, FULL_BUDGET, INDEX_MAX};

/// What the model reads of a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every memory in full.
    Full,
    /// The kind and title of every memory.
    Index,
    /// Candidates found by the words of the query, with a little content.
    Candidates,
}

impl Mode {
    /// The name that events and the CLI show.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Full => "full",
            Mode::Index => "index",
            Mode::Candidates => "candidates",
        }
    }
}

/// The view of a project that fits the model: everything when it is small
/// enough, the index when there are not many, candidates above that.
pub fn choose_mode(memories: &[Memory]) -> Mode {
    let chars: usize = memories.iter().map(|m| m.draft.content.chars().count()).sum();
    if memories.len() <= INDEX_MAX && chars <= FULL_BUDGET {
        Mode::Full
    } else if memories.len() <= INDEX_MAX {
        Mode::Index
    } else {
        Mode::Candidates
    }
}

/// One line per memory, numbered from 1 in the order given. Content is shown
/// on one line; candidates show only its first characters.
pub fn lines(mode: Mode, memories: &[Memory]) -> Vec<String> {
    memories
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let n = i + 1;
            let kind = kind_name(m.draft.kind);
            let title = flat(&m.draft.title, None);
            match mode {
                Mode::Full => format!("{n} | {kind} | {title} | {}", flat(&m.draft.content, None)),
                Mode::Index => format!("{n} | {kind} | {title}"),
                Mode::Candidates => {
                    format!("{n} | {title} | {}", flat(&m.draft.content, Some(CANDIDATE_CHARS)))
                }
            }
        })
        .collect()
}

/// An order of `0..len` that depends only on `seed`, so that the model never
/// sees the order of the store.
pub fn permutation(len: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..len).collect();
    let mut state = seed;
    for i in (1..len).rev() {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let j = usize::try_from((state >> 33) % (i as u64 + 1)).unwrap_or_default();
        order.swap(i, j);
    }
    order
}

/// The memories that the answer `{"ids": [...]}` picks, as 0-based positions in
/// the lines the model read. Numbers and numeric strings count; anything else,
/// positions out of range and repeats are dropped; `limit` 0 keeps all. An
/// empty list means nothing is relevant. An answer that is not that object is
/// an error.
pub fn parse_picks(answer: &str, count: usize, limit: usize) -> Result<Vec<usize>> {
    let object = json_object(answer)?;
    let ids = object.get("ids").and_then(Value::as_array).context("the answer has no \"ids\" list")?;
    let mut picks: Vec<usize> = vec![];
    for id in ids {
        let position = match id {
            Value::Number(n) => n.as_u64().and_then(|n| usize::try_from(n).ok()),
            Value::String(s) => s.trim().parse::<usize>().ok(),
            _ => None,
        };
        match position.filter(|n| (1..=count).contains(n)) {
            Some(n) if !picks.contains(&(n - 1)) => picks.push(n - 1),
            _ => {}
        }
    }
    if limit > 0 {
        picks.truncate(limit);
    }
    Ok(picks)
}

/// The keywords of the answer `{"keywords": [...]}`, trimmed, without repeats.
pub fn parse_keywords(answer: &str) -> Result<Vec<String>> {
    let object = json_object(answer)?;
    let words =
        object.get("keywords").and_then(Value::as_array).context("the answer has no \"keywords\" list")?;
    let mut out: Vec<String> = vec![];
    for word in words.iter().filter_map(Value::as_str).map(str::trim).filter(|w| !w.is_empty()) {
        if !out.iter().any(|known| known == word) {
            out.push(word.to_owned());
        }
    }
    Ok(out)
}

/// The answer `{"1": "word word", ...}` about a numbered list, as positions of
/// the list with their text. What is not in the list or is empty is dropped.
pub fn parse_numbered(answer: &str, length: usize) -> Result<Vec<(usize, String)>> {
    let Value::Object(object) = json_object(answer)? else { bail!("the answer has no JSON object") };
    let mut out = vec![];
    for (number, text) in object {
        let position = number.trim().parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let Some(position) = position.filter(|position| *position < length) else { continue };
        let text = match text {
            Value::String(text) => text,
            Value::Array(words) => words.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            _ => continue,
        };
        if !text.trim().is_empty() {
            out.push((position, text));
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// The JSON object in an answer, even inside a code fence or some prose.
fn json_object(answer: &str) -> Result<Value> {
    let (Some(start), Some(end)) = (answer.find('{'), answer.rfind('}')) else {
        bail!("the answer has no JSON object");
    };
    if end < start {
        bail!("the answer has no JSON object");
    }
    match serde_json::from_str::<Value>(&answer[start..=end]) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => bail!("the answer has no JSON object"),
        Err(e) => bail!("bad answer: {e}"),
    }
}

/// The first ones, and then the others that are not among them, up to `limit`.
pub fn merged(first: Vec<Memory>, then: Vec<Memory>, limit: usize) -> Vec<Memory> {
    let mut all = first;
    for memory in then {
        if !all.iter().any(|known| known.id == memory.id) {
            all.push(memory);
        }
    }
    all.truncate(limit);
    all
}

/// Collapses whitespace; `max` caps it in characters, with an ellipsis.
fn flat(text: &str, max: Option<usize>) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match max {
        Some(max) if one.chars().count() > max => format!("{}…", one.chars().take(max).collect::<String>()),
        _ => one,
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::{MemoryDraft, MemoryKind};

    use super::*;

    fn memory(id: i64, title: &str, content: &str) -> Memory {
        Memory {
            id,
            project: 1,
            draft: MemoryDraft {
                kind: MemoryKind::Gotcha,
                title: title.into(),
                content: content.into(),
                ..Default::default()
            },
            pinned: false,
            by: Default::default(),
            created_at: 0,
            updated_at: 0,
            revision: 1,
            trust: Default::default(),
        }
    }

    #[test]
    fn numbers_and_numeric_strings_are_positions() {
        let picks = parse_picks(r#"{"ids": [2, "3", " 4 ", "x", null, 2.5]}"#, 5, 0).unwrap();
        assert_eq!(picks, [1, 2, 3]);
    }

    /// Out of range and repeated ids are dropped.
    #[test]
    fn invalid_and_repeated_positions_are_dropped() {
        let answer = r#"Creo que {"ids": [1, 999, 2, 1, 0, -3]} son los relevantes"#;
        assert_eq!(parse_picks(answer, 2, 0).unwrap(), [0, 1]);
    }

    #[test]
    fn the_limit_keeps_the_first_picks() {
        assert_eq!(parse_picks(r#"{"ids": [3, 1, 2]}"#, 3, 2).unwrap(), [2, 0]);
    }

    #[test]
    fn a_code_fence_around_the_answer_is_tolerated() {
        let answer = "```json\n{\"ids\": [\"2\"]}\n```";
        assert_eq!(parse_picks(answer, 2, 0).unwrap(), [1]);
    }

    /// An empty list says nothing is relevant; garbage is an error.
    #[test]
    fn empty_is_nothing_and_garbage_is_an_error() {
        assert_eq!(parse_picks(r#"{"ids": []}"#, 3, 0).unwrap(), Vec::<usize>::new());
        assert!(parse_picks("no sé", 3, 0).is_err());
        assert!(parse_picks("{ids: [1]}", 3, 0).is_err());
        assert!(parse_picks("[1, 2]", 3, 0).is_err());
        assert!(parse_picks("{}", 3, 0).is_err(), "an answer without the list is not an empty one");
    }

    #[test]
    fn keywords_are_trimmed_and_unique() {
        let words =
            parse_keywords(r#"{"keywords": [" facturación ", "billing", "billing", 3, ""]}"#).unwrap();
        assert_eq!(words, ["facturación", "billing"]);
        assert!(parse_keywords("sin json").is_err());
    }

    #[test]
    fn a_numbered_answer_is_read_by_position() {
        let answer = r#"Sure: {"2": "money price", "1": ["db", "base"], "9": "x", "a": "y", "3": " "}"#;
        let read = parse_numbered(answer, 3).unwrap();
        assert_eq!(read, [(0, "db base".to_owned()), (1, "money price".to_owned())]);
        assert!(parse_numbered("no sé", 3).is_err());
    }

    #[test]
    fn the_view_depends_on_the_size() {
        let small = vec![memory(1, "a", "corto")];
        assert_eq!(choose_mode(&small), Mode::Full);
        let big: Vec<Memory> = (0..5).map(|i| memory(i, "t", &"z".repeat(7000))).collect();
        assert_eq!(choose_mode(&big), Mode::Index, "over the budget the content is not sent");
        let many: Vec<Memory> = (0..=INDEX_MAX as i64).map(|i| memory(i, "t", "")).collect();
        assert_eq!(choose_mode(&many), Mode::Candidates);
    }

    #[test]
    fn lines_are_numbered_and_one_line_each() {
        let ms = vec![memory(1, "Canary", "5 por\n  ciento"), memory(2, "Otra", "x")];
        assert_eq!(lines(Mode::Full, &ms), ["1 | gotcha | Canary | 5 por ciento", "2 | gotcha | Otra | x"]);
        assert_eq!(lines(Mode::Index, &ms)[0], "1 | gotcha | Canary");
        let long = memory(3, "T", &"x".repeat(300));
        let cut = &lines(Mode::Candidates, &[long])[0];
        assert_eq!(cut, &format!("1 | T | {}…", "x".repeat(200)));
    }

    #[test]
    fn merging_keeps_the_order_and_repeats_nothing() {
        let list = |ids: &[i64]| ids.iter().map(|id| memory(*id, "t", "c")).collect::<Vec<_>>();
        let ids =
            |limit| merged(list(&[3, 1]), list(&[1, 2, 4]), limit).iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!((ids(8), ids(3), ids(1)), (vec![3, 1, 2, 4], vec![3, 1, 2], vec![3]));
    }

    #[test]
    fn permutations_are_complete_and_depend_on_the_seed() {
        let a = permutation(20, 7);
        let mut sorted = a.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
        assert_eq!(a, permutation(20, 7));
        assert_ne!(a, permutation(20, 8));
        assert_ne!(a, (0..20).collect::<Vec<_>>());
    }
}
