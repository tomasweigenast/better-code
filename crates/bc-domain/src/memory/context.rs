//! The memory block that starts a prompt: pinned first, then what matters to
//! the work, within a budget. It is framed as notes, never as instructions.

use std::collections::BTreeSet;

use bc_proto::{FolderId, Memory};

use super::draft::kind_name;
use super::policy::CONTEXT_BUDGET;

/// After a memory whose files changed.
const STALE: &str = "(its files changed since: check it)";

/// The lines of a context block and the memories that they are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextItems {
    pub text: String,
    pub ids: Vec<i64>,
}

/// The memories of a context, in the order they are given except that the
/// pinned ones go first. Repeats are dropped; a memory that does not fit the
/// budget ends the block. `folder_name` gives the alias of a folder, and
/// `is_stale` is only asked about the ones that are told.
pub fn context_items(
    memories: &[Memory],
    folder_name: impl Fn(FolderId) -> Option<String>,
    is_stale: impl Fn(&Memory) -> bool,
) -> ContextItems {
    let mut ordered: Vec<&Memory> = memories.iter().collect();
    ordered.sort_by_key(|m| !m.pinned);
    let mut seen = BTreeSet::new();
    let mut text = String::new();
    let mut ids = vec![];
    for memory in ordered {
        if !seen.insert(memory.id) {
            continue;
        }
        let mut line = line(memory, &folder_name);
        if is_stale(memory) {
            line = format!("{} {STALE}\n", line.trim_end());
        }
        if text.chars().count() + line.chars().count() > CONTEXT_BUDGET {
            break;
        }
        text.push_str(&line);
        ids.push(memory.id);
    }
    ContextItems { text: text.trim_end().to_owned(), ids }
}

/// One memory as a bullet: `- [pinned · gotcha] title: content (m12 · author · date · folder)`.
fn line(m: &Memory, folder_name: &impl Fn(FolderId) -> Option<String>) -> String {
    let kind = kind_name(m.draft.kind);
    let tag = if m.pinned { format!("pinned · {kind}") } else { kind.to_owned() };
    let mut meta = vec![format!("m{}", m.id)];
    if !m.by.author.is_empty() {
        meta.push(m.by.author.clone());
    }
    meta.push(day(m.updated_at));
    if let Some(name) = m.draft.folder.and_then(folder_name) {
        meta.push(name);
    }
    format!(
        "- [{tag}] {}: {} ({})\n",
        flat(&m.draft.title, 160),
        flat(&m.draft.content, 400),
        meta.join(" · ")
    )
}

/// Collapses whitespace and caps the text in characters, with an ellipsis.
fn flat(text: &str, max: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max { format!("{}…", one.chars().take(max).collect::<String>()) } else { one }
}

/// The UTC day of a moment, as `2026-12-23`.
pub(super) fn day(millis: i64) -> String {
    // Howard Hinnant's civil_from_days, for days since 1970-01-01.
    let z = millis.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use bc_proto::{MemoryDraft, MemoryKind, Provenance};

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
            by: Provenance { author: "claude/sonnet".into(), ..Default::default() },
            created_at: 0,
            updated_at: 1_800_000_000_000,
            revision: 1,
            trust: Default::default(),
        }
    }

    #[test]
    fn a_line_has_the_pin_kind_title_content_and_meta() {
        let mut m = memory(12, "Regla de fijado", "siempre usar la rama main");
        m.pinned = true;
        m.draft.folder = Some(3);
        let items = context_items(&[m], |id| (id == 3).then(|| "api".to_owned()), |_| false);
        assert_eq!(
            items.text,
            "- [pinned · gotcha] Regla de fijado: siempre usar la rama main (m12 · claude/sonnet · 2027-01-15 · api)"
        );
        assert_eq!(items.ids, [12]);
    }

    #[test]
    fn pinned_come_first_and_repeats_are_dropped() {
        let pinned = {
            let mut m = memory(9, "Fijada", "x");
            m.pinned = true;
            m
        };
        let items = context_items(
            &[memory(1, "Uno", "a"), pinned.clone(), memory(1, "Uno", "a")],
            |_| None,
            |m| m.id == 1,
        );
        let titles: Vec<&str> = items.text.lines().collect();
        assert!(titles[0].contains("Fijada") && titles[1].contains("Uno"), "{items:?}");
        assert_eq!(items.ids, [9, 1]);
        let stale: Vec<bool> = titles.iter().map(|line| line.ends_with(STALE)).collect();
        assert_eq!(stale, [false, true], "it stays where it was: {items:?}");
    }

    /// The budget holds
    /// and the content is cut.
    #[test]
    fn the_budget_holds_and_content_is_cut() {
        let many: Vec<Memory> =
            (0..40).map(|i| memory(i, &format!("Hecho {i}"), &"contenido largo ".repeat(40))).collect();
        let items = context_items(&many, |_| None, |_| true);
        assert!(items.text.chars().count() <= CONTEXT_BUDGET, "{}", items.text.chars().count());
        assert!(!items.ids.is_empty() && items.ids.len() < 40);
        let first = items.text.lines().next().unwrap();
        assert!(first.len() < 700 && first.contains('…'), "content cut to 400 characters: {first}");
    }

    #[test]
    fn the_lines_are_exactly_the_counted_ones() {
        let many: Vec<Memory> = (0..40).map(|i| memory(i, "Hecho", &"x".repeat(400))).collect();
        let items = context_items(&many, |_| None, |_| true);
        assert_eq!(items.text.lines().count(), items.ids.len());
        assert!(items.text.lines().all(|l| l.starts_with("- [gotcha] Hecho: ")));
    }

    #[test]
    fn days_are_utc_calendar_days() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(1_800_000_000_000), "2027-01-15");
        assert_eq!(day(951_782_400_000), "2000-02-29");
    }
}
