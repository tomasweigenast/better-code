//! What a memory says: cleaned before it is saved, and changed by edits.

use anyhow::{Result, bail, ensure};
use bc_proto::{MemoryDraft, MemoryEdit, MemoryKind};

use super::text::fold;
use crate::redact::redact;

/// Characters of a title. One line.
pub const MAX_TITLE: usize = 200;
/// Characters of content. Longer ones are refused, not cut.
pub const MAX_CONTENT: usize = 8000;
/// Characters of a topic, after it is normalized.
pub const MAX_TOPIC: usize = 120;
/// Characters of the keywords. One line.
pub const MAX_KEYWORDS: usize = 300;

/// Redacts, trims and checks a draft. Every draft goes through here before
/// it is saved or proposed: the store keeps what it is given.
pub fn clean_draft(draft: MemoryDraft) -> Result<MemoryDraft> {
    let title = one_line(&redact(&draft.title));
    let content = redact(&draft.content).trim().to_owned();
    ensure!(!title.is_empty(), "title is required");
    ensure!(title.chars().count() <= MAX_TITLE, "title: more than {MAX_TITLE} characters");
    ensure!(!content.is_empty(), "content is required");
    let length = content.chars().count();
    ensure!(
        length <= MAX_CONTENT,
        "content: {length} characters, the limit is {MAX_CONTENT}; make it shorter or split it"
    );
    let topic = draft.topic.as_deref().map(|t| normalize_topic(&redact(t))).filter(|t| !t.is_empty());
    let keywords = one_line(&redact(&draft.keywords));
    ensure!(keywords.chars().count() <= MAX_KEYWORDS, "keywords: more than {MAX_KEYWORDS} characters");
    Ok(MemoryDraft { kind: draft.kind, title, content, topic, folder: draft.folder, keywords })
}

/// The draft with the fields of `edit` changed, cleaned like any draft.
/// An empty topic removes it, and so do empty keywords; folder 0 means the
/// whole project.
pub fn apply(draft: &MemoryDraft, edit: &MemoryEdit) -> Result<MemoryDraft> {
    let mut next = draft.clone();
    if let Some(kind) = edit.kind {
        next.kind = kind;
    }
    if let Some(title) = &edit.title {
        next.title = title.clone();
    }
    if let Some(content) = &edit.content {
        next.content = content.clone();
    }
    if let Some(topic) = &edit.topic {
        next.topic = Some(topic.clone());
    }
    if let Some(folder) = edit.folder {
        next.folder = (folder != 0).then_some(folder);
    }
    if let Some(keywords) = &edit.keywords {
        next.keywords = keywords.clone();
    }
    clean_draft(next)
}

/// Keywords that nobody can correct, as a model writes them: redacted, in one
/// line, and without the words that don't fit.
pub fn fit_keywords(text: &str) -> String {
    let mut out = String::new();
    for word in redact(text).split_whitespace() {
        if out.chars().count() + word.chars().count() >= MAX_KEYWORDS {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The key that makes two titles the same: case, accents and spaces do not
/// matter.
pub fn title_key(title: &str) -> String {
    fold(title).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The stable topic key, e.g. `db/engine`: lowercase, `a-z 0-9 / _ .`, and any
/// other run becomes one `-`. At most [`MAX_TOPIC`] characters.
pub fn normalize_topic(topic: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in topic.trim().to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '_' | '.') {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    trimmed.chars().take(MAX_TOPIC).collect()
}

/// The kind named in text. Empty means a fact, as it does when nobody says.
pub fn parse_kind(text: &str) -> Result<MemoryKind> {
    Ok(match text.trim().to_lowercase().as_str() {
        "" | "fact" => MemoryKind::Fact,
        "decision" => MemoryKind::Decision,
        "convention" => MemoryKind::Convention,
        "gotcha" => MemoryKind::Gotcha,
        other => bail!("kind {other:?}: must be one of decision, convention, gotcha, fact"),
    })
}

/// The name of a kind, as the text and the protocol write it.
pub fn kind_name(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Decision => "decision",
        MemoryKind::Convention => "convention",
        MemoryKind::Gotcha => "gotcha",
        MemoryKind::Fact => "fact",
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(title: &str, content: &str) -> MemoryDraft {
        MemoryDraft { title: title.into(), content: content.into(), ..Default::default() }
    }

    #[test]
    fn topics_are_normalized_as_before() {
        for (input, want) in
            [("Conv/Fechas", "conv/fechas"), ("  db engine v2 ", "db-engine-v2"), ("--a__b--", "a__b")]
        {
            assert_eq!(normalize_topic(input), want);
        }
    }

    #[test]
    fn topic_is_cut_to_its_limit() {
        assert_eq!(normalize_topic(&"a".repeat(300)).chars().count(), MAX_TOPIC);
    }

    #[test]
    fn refuses_what_the_store_cannot_keep() {
        assert!(clean_draft(draft("   ", "c")).unwrap_err().to_string().contains("title is required"));
        assert!(clean_draft(draft("t", "  ")).unwrap_err().to_string().contains("content is required"));
        let long = "x".repeat(MAX_CONTENT + 1);
        let err = clean_draft(draft("t", &long)).unwrap_err().to_string();
        assert!(err.contains("8001 characters") && err.contains("limit is 8000"), "{err}");
        assert!(clean_draft(draft(&"t".repeat(MAX_TITLE + 1), "c")).is_err());
        assert!(clean_draft(draft(&"t".repeat(MAX_TITLE), "c")).is_ok());
        assert!(clean_draft(draft("t", &"é".repeat(MAX_CONTENT))).is_ok(), "limits count characters");
        let keywords = |n| MemoryDraft { keywords: "k".repeat(n), ..draft("t", "c") };
        assert!(clean_draft(keywords(MAX_KEYWORDS + 1)).is_err());
        assert!(clean_draft(keywords(MAX_KEYWORDS)).is_ok());
    }

    #[test]
    fn the_keywords_of_a_model_are_made_to_fit() {
        assert_eq!(fit_keywords(" base \n de  datos "), "base de datos");
        assert!(!fit_keywords("clave password=hunter2").contains("hunter2"));
        let long = fit_keywords(&"palabra ".repeat(100));
        let draft = MemoryDraft { keywords: long.clone(), ..draft("t", "c") };
        assert!(long.ends_with("palabra") && clean_draft(draft).is_ok(), "{long}");
    }

    #[test]
    fn title_is_one_line_and_content_is_trimmed() {
        let clean = clean_draft(draft("  Usar\n  SQLite   con WAL ", "\n  texto  \n")).unwrap();
        assert_eq!((clean.title.as_str(), clean.content.as_str()), ("Usar SQLite con WAL", "texto"));
    }

    #[test]
    fn nothing_dirty_gets_through() {
        let dirty = clean_draft(MemoryDraft {
            title: "Credenciales password=hunter2".into(),
            content: concat!(
                "token ",
                "AKIA",
                "IOSFODNN7EXAMPLE",
                " y Bearer abcdefghijklmnop1234 en https://ana:s3cr3tpass@db.x/y"
            )
            .into(),
            topic: Some(concat!("Conv/token=", "sk-", "abcdefghijklmnopqrstuvwx").into()),
            keywords: "acceso\n password=hunter2".into(),
            ..Default::default()
        })
        .unwrap();
        let text = format!("{} {} {:?} {}", dirty.title, dirty.content, dirty.topic, dirty.keywords);
        assert!(dirty.keywords.starts_with("acceso password="), "one line: {}", dirty.keywords);
        for leak in [
            "hunter2",
            concat!("AKIA", "IOSFODNN7EXAMPLE"),
            "abcdefghijklmnop1234",
            "s3cr3tpass",
            concat!("sk-", "abcdefghij"),
        ] {
            assert!(!text.contains(leak), "{leak} got through: {text}");
        }
        assert_eq!(dirty.topic.as_deref(), Some("conv/token-redacted"), "a redacted topic is normalized");
    }

    #[test]
    fn empty_topic_is_no_topic() {
        assert_eq!(
            clean_draft(MemoryDraft { topic: Some(" - ".into()), ..draft("t", "c") }).unwrap().topic,
            None
        );
    }

    #[test]
    fn apply_changes_only_what_it_names() {
        let before = MemoryDraft {
            kind: MemoryKind::Gotcha,
            title: "Antes".into(),
            content: "contenido".into(),
            topic: Some("db".into()),
            folder: Some(4),
            keywords: "motor".into(),
        };
        let edit = MemoryEdit { title: Some("Después".into()), ..Default::default() };
        let after = apply(&before, &edit).unwrap();
        assert_eq!(after, MemoryDraft { title: "Después".into(), ..before.clone() });

        let edit = MemoryEdit {
            topic: Some(String::new()),
            folder: Some(0),
            keywords: Some(String::new()),
            ..Default::default()
        };
        let cleared = apply(&before, &edit).unwrap();
        assert_eq!((cleared.topic, cleared.folder, &*cleared.keywords), (None, None, ""));
    }

    #[test]
    fn apply_validates_the_result() {
        let before = draft("t", "c");
        assert!(apply(&before, &MemoryEdit { title: Some("  ".into()), ..Default::default() }).is_err());
        assert!(apply(&before, &MemoryEdit { content: Some(String::new()), ..Default::default() }).is_err());
    }

    /// The kinds: empty is a fact, anything else is refused.
    #[test]
    fn parses_kinds_with_a_clear_error() {
        assert_eq!(parse_kind("").unwrap(), MemoryKind::Fact);
        assert_eq!(parse_kind(" Decision ").unwrap(), MemoryKind::Decision);
        assert_eq!(parse_kind("GOTCHA").unwrap(), MemoryKind::Gotcha);
        let err = parse_kind("random").unwrap_err().to_string();
        assert!(err.contains("\"random\"") && err.contains("decision, convention, gotcha, fact"), "{err}");
    }

    #[test]
    fn title_key_ignores_case_accents_and_spaces() {
        assert_eq!(title_key("Redis  Streams pierde"), title_key("redis streams PIERDE"));
        assert_eq!(title_key("Canción"), title_key("cancion"));
        assert_ne!(title_key("Redis"), title_key("Redis streams"));
    }
}
