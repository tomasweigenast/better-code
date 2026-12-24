//! Turning text into the words that the index finds, and a query into the
//! text query that SQLite's FTS5 runs. Spanish and English, with and without
//! accents, plurals, and identifiers such as `camelCase` or `src/db/mod.rs`.
//!
//! The rules are small on purpose. A word is a run of letters and digits,
//! lowercased, with its accents removed. A word gives its own form and its
//! singular candidates (`files` → `files`, `file`; `policies` → `policy`).
//! A camelCase word also gives its parts (`camel`, `case`). The index keeps
//! the forms that FTS5's tokenizer does not produce on its own, in `words`;
//! a query ORs the forms of each of its words, so both sides meet.

use std::collections::BTreeSet;

use super::policy::{PHRASE_MATCH, PHRASE_WORDS, PHRASES_MAX, WEAK_BELOW};
use crate::redact::redact;

/// Words of a query that are read. The rest of a long query is dropped.
const MAX_WORDS: usize = 32;

/// Stopwords of Spanish and English, already folded (no accents). Only the
/// fill search drops them.
const STOPWORDS: &[&str] = &[
    "de", "la", "el", "que", "en", "y", "a", "los", "las", "del", "se", "por", "con", "un", "una", "para",
    "es", "lo", "como", "cuando", "cual", "si", "no", "al", "su", "sus", "o", "pero", "son", "hay", "mas",
    "muy", "cuanto", "donde", "the", "of", "to", "in", "and", "is", "we", "how", "do", "why", "what",
    "which", "our", "for", "on", "at", "be", "it", "an", "by", "from", "are", "does", "did", "when", "where",
    "who", "this", "that",
];

/// The text queries of a search. Both are FTS5 expressions, and `None` when
/// there is nothing to look for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextQueries {
    /// Every word must match (the strict search).
    pub strict: Option<String>,
    /// Any keyword that is not a stopword matches (the fill search).
    pub fill: Option<String>,
}

/// A word of a query or a text: its folded form and its variants.
struct Group {
    whole: String,
    variants: Vec<String>,
}

impl Group {
    fn is_stopword(&self) -> bool {
        STOPWORDS.contains(&self.whole.as_str())
    }
}

/// A sentence of a request. What a long request is about can be in one of them,
/// where the words of the others don't hide it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phrase {
    pub queries: TextQueries,
    /// The FTS5 expression of each word that is not a stopword, once each.
    pub words: Vec<String>,
}

/// The sentences of a request that say something. The request is redacted
/// first, as in [`text_queries`].
pub fn phrases(request: &str) -> Vec<Phrase> {
    let mut out: Vec<Phrase> = vec![];
    for sentence in sentences(&redact(request)) {
        let groups = groups(sentence, MAX_WORDS);
        let mut words: Vec<String> = vec![];
        for group in groups.iter().filter(|g| !g.is_stopword()) {
            let word = or_group(&group.variants);
            if !words.contains(&word) {
                words.push(word);
            }
        }
        let phrase = Phrase { queries: queries_of(&groups), words };
        if !phrase.words.is_empty() && !out.contains(&phrase) {
            out.push(phrase);
        }
        if out.len() == PHRASES_MAX {
            break;
        }
    }
    out
}

/// A dot inside a word, as in `src/db/mod.rs`, ends nothing.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split(['!', '?', ';', '\n']).flat_map(|line| line.split(". "))
}

/// How much a word says, if `having` of the `total` memories have it.
pub fn word_weight(total: usize, having: usize) -> f64 {
    ((total as f64 + 1.0) / (having as f64 + 0.5)).ln()
}

/// How much a memory matches a phrase, from 0 to 1, or nothing if it is too
/// little. `words` has the weight of each word, and whether the memory has it;
/// `strict` is whether some memory has all of them.
pub fn phrase_match(words: impl IntoIterator<Item = (f64, bool)>, strict: bool) -> Option<f64> {
    let (mut common, mut found, mut all) = (0, 0.0, 0.0);
    for (weight, has) in words {
        all += weight;
        if has {
            common += 1;
            found += weight;
        }
    }
    let share = if all > 0.0 { found / all } else { 0.0 };
    ((strict || common >= PHRASE_WORDS) && share >= PHRASE_MATCH).then_some(share)
}

/// What a search asks of the text queries. The query is redacted first, so
/// a secret typed into it never reaches the index or a model.
pub fn text_queries(query: &str) -> TextQueries {
    queries_of(&groups(&redact(query), MAX_WORDS))
}

fn queries_of(groups: &[Group]) -> TextQueries {
    if groups.is_empty() {
        return TextQueries::default();
    }
    let strict = groups.iter().map(|g| or_group(&g.variants)).collect::<Vec<_>>().join(" AND ");
    let keywords: Vec<&Group> = groups.iter().filter(|g| !g.is_stopword()).collect();
    let fill = (!keywords.is_empty()).then(|| {
        let mut all: Vec<&str> = vec![];
        for variant in keywords.iter().flat_map(|g| g.variants.iter().map(String::as_str)) {
            if !all.contains(&variant) {
                all.push(variant);
            }
        }
        all.iter().map(|v| quoted(v)).collect::<Vec<_>>().join(" OR ")
    });
    TextQueries { strict: Some(strict), fill }
}

/// The words of a text that the tokenizer does not give by itself, for the
/// `words` column of the index, and its keywords, which are only there. Title,
/// topic and content are read together.
pub fn index_words(title: &str, topic: &str, content: &str, keywords: &str) -> String {
    let texts = [title, topic, content];
    let own_groups: Vec<Group> = texts.iter().flat_map(|t| groups(t, usize::MAX)).collect();
    let own: BTreeSet<&str> = own_groups.iter().map(|g| g.whole.as_str()).collect();
    let keywords = groups(keywords, usize::MAX);
    let mut extra = BTreeSet::new();
    for group in own_groups.iter().chain(&keywords) {
        for variant in &group.variants {
            if !own.contains(variant.as_str()) {
                extra.insert(variant.as_str());
            }
        }
    }
    extra.into_iter().collect::<Vec<_>>().join(" ")
}

/// The words of a memory that are not stopwords, once each, with their forms.
pub(super) fn note_words(text: &str) -> Vec<Vec<String>> {
    let mut seen = BTreeSet::new();
    let groups = groups(text, usize::MAX).into_iter().filter(|group| !group.is_stopword());
    groups.filter(|group| seen.insert(group.whole.clone())).map(|group| group.variants).collect()
}

/// Whether a strict search with this many hits is weak, so that a model
/// should look at the project as well.
pub fn is_weak(strict_hits: usize) -> bool {
    strict_hits < WEAK_BELOW
}

/// Lowercase, with accents removed: the form the index and the queries share.
pub(super) fn fold(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(fold_char).collect()
}

fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    }
}

/// The words of a text, each with the variants it is found by.
fn groups(text: &str, max: usize) -> Vec<Group> {
    runs(text)
        .into_iter()
        .take(max)
        .map(|run| {
            let whole = fold(&run.iter().collect::<String>());
            let mut variants = forms(&whole);
            let parts = camel_parts(&run);
            for part in &parts {
                for form in forms(part) {
                    if !variants.contains(&form) {
                        variants.push(form);
                    }
                }
            }
            Group { whole, variants }
        })
        .collect()
}

/// Runs of letters and digits, in their own case, as FTS5 splits them.
fn runs(text: &str) -> Vec<Vec<char>> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().collect())
        .collect()
}

/// The parts of a camelCase or PascalCase word, folded. Empty if it is one part.
fn camel_parts(run: &[char]) -> Vec<String> {
    let mut parts = vec![];
    let mut start = 0;
    for i in 1..run.len() {
        let (prev, cur) = (run[i - 1], run[i]);
        let next_lower = run.get(i + 1).is_some_and(|n| n.is_lowercase());
        let boundary = ((prev.is_lowercase() || prev.is_ascii_digit()) && cur.is_uppercase())
            || (prev.is_uppercase() && cur.is_uppercase() && next_lower);
        if boundary {
            parts.push(fold(&run[start..i].iter().collect::<String>()));
            start = i;
        }
    }
    if parts.is_empty() {
        return parts;
    }
    parts.push(fold(&run[start..].iter().collect::<String>()));
    parts
}

/// A folded word and its singular candidates. Light and explainable: only
/// the plural endings of English and Spanish.
fn forms(word: &str) -> Vec<String> {
    let mut out = vec![word.to_owned()];
    let mut add = |form: String| {
        if !out.contains(&form) {
            out.push(form);
        }
    };
    let len = word.chars().count();
    if let Some(stem) = word.strip_suffix("ies").filter(|_| len >= 5) {
        add(format!("{stem}y"));
        return out;
    }
    if let Some(stem) = word.strip_suffix("es").filter(|_| len >= 5) {
        add(stem.to_owned());
    }
    if let Some(stem) = word.strip_suffix('s').filter(|_| len >= 4 && !word.ends_with("ss")) {
        add(stem.to_owned());
    }
    out
}

fn or_group(variants: &[String]) -> String {
    match variants {
        [one] => quoted(one),
        many => format!("({})", many.iter().map(|v| quoted(v)).collect::<Vec<_>>().join(" OR ")),
    }
}

/// A word in FTS5 double quotes. The words are letters and digits only, so
/// nothing in them can be read as syntax.
fn quoted(word: &str) -> String {
    format!("\"{word}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_removes_accents_and_case() {
        assert_eq!(fold("Canción DÉJÀ Ñandú"), "cancion deja nandu");
    }

    #[test]
    fn forms_give_the_singular_and_the_plural() {
        assert_eq!(forms("files"), ["files", "fil", "file"]);
        assert_eq!(forms("policies"), ["policies", "policy"], "-ies gives -y only");
        assert_eq!(forms("conexiones"), ["conexiones", "conexion", "conexione"]);
        assert_eq!(forms("boxes"), ["boxes", "box", "boxe"]);
        assert_eq!(forms("class"), ["class"], "a double s is not a plural");
        assert_eq!(forms("db"), ["db"]);
    }

    #[test]
    fn camel_case_gives_its_parts() {
        let parts = camel_parts(&"camelCase".chars().collect::<Vec<_>>());
        assert_eq!(parts, ["camel", "case"]);
        let parts = camel_parts(&"HTTPServer".chars().collect::<Vec<_>>());
        assert_eq!(parts, ["http", "server"]);
        assert!(camel_parts(&"plain".chars().collect::<Vec<_>>()).is_empty());
    }

    #[test]
    fn index_words_keep_only_what_the_tokenizer_does_not_give() {
        let words = index_words("Usar camelCase", "db/engine", "los archivos en src/db/mod.rs", "Módulos db");
        let set: BTreeSet<&str> = words.split(' ').collect();
        assert!(set.contains("camel") && set.contains("case"), "{words}");
        assert!(set.contains("archivo"), "{words}");
        assert!(!set.contains("src") && !set.contains("db"), "tokens are not repeated: {words}");
        assert!(!set.contains("camelcase"), "{words}");
        assert!(set.contains("modulos") && set.contains("modulo"), "keywords come with their forms: {words}");
    }

    #[test]
    fn strict_needs_every_word_and_fill_only_keywords() {
        let q = text_queries("¿cómo hacemos canary?");
        assert_eq!(q.strict.as_deref(), Some("\"como\" AND (\"hacemos\" OR \"hacemo\") AND \"canary\""));
        assert_eq!(q.fill.as_deref(), Some("\"hacemos\" OR \"hacemo\" OR \"canary\""));
    }

    #[test]
    fn a_word_with_plural_forms_is_an_or_group() {
        let q = text_queries("archivos");
        assert_eq!(q.strict.as_deref(), Some("(\"archivos\" OR \"archivo\")"));
    }

    #[test]
    fn identifiers_match_their_parts_too() {
        let q = text_queries("camelCase");
        assert_eq!(q.strict.as_deref(), Some("(\"camelcase\" OR \"camel\" OR \"case\")"));
        let q = text_queries("snake_case");
        assert_eq!(q.strict.as_deref(), Some("\"snake\" AND \"case\""));
    }

    #[test]
    fn only_stopwords_have_no_fill() {
        let q = text_queries("¿cómo es el de?");
        assert!(q.strict.is_some());
        assert_eq!(q.fill, None);
        assert_eq!(text_queries("  \u{1F680} ! ").strict, None, "nothing to look for");
    }

    #[test]
    fn a_request_is_read_by_sentences() {
        let request = "Arreglá el menú. ¿Y src/db/mod.rs? Es de el. arreglá el menú!\nUsá canary; gracias";
        let words: Vec<_> = phrases(request).into_iter().map(|p| p.words.join(" ")).collect();
        assert_eq!(
            words,
            [
                r#""arregla" "menu""#,
                r#""src" "db" "mod" "rs""#,
                r#""usa" "canary""#,
                r#"("gracias" OR "gracia")"#
            ],
            "without what says nothing or is repeated"
        );
        assert_eq!(phrases("una sola frase").len(), 1);
        assert_eq!(phrases(&"palabra. otra; ".repeat(100)).len(), 2);
        let many: String = (0..100).map(|n| format!("frase{n}\n")).collect();
        assert_eq!(phrases(&many).len(), PHRASES_MAX);
    }

    #[test]
    fn a_phrase_matches_by_the_weight_of_its_words() {
        let (rare, common) = (word_weight(100, 1), word_weight(100, 60));
        assert!(rare > 4.0 && common < 0.6 && word_weight(1, 1) > 0.0);
        assert!(phrase_match([(rare, true), (common, true), (common, false)], false).unwrap() > 0.8);
        assert_eq!(phrase_match([(rare, true), (common, false)], false), None, "one word is not enough");
        assert!(phrase_match([(rare, true), (common, false)], true).is_some(), "unless some memory has all");
        let little = [(common, true), (common, true), (rare, false)];
        assert_eq!(phrase_match(little, true), None, "they say little of the phrase");
        assert_eq!(phrase_match([], true), None);
    }

    /// No query may break FTS5: outside quotes only the words AND, OR, NOT
    /// and parentheses, and inside quotes only letters and digits.
    #[test]
    fn nasty_queries_stay_valid_fts5() {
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
        ];
        for query in nasty {
            for expr in [text_queries(query).strict, text_queries(query).fill].into_iter().flatten() {
                assert_fts5_safe(&expr, query);
            }
            for word in phrases(query).into_iter().flat_map(|phrase| phrase.words) {
                assert_fts5_safe(&word, query);
            }
        }
    }

    fn assert_fts5_safe(expr: &str, query: &str) {
        let mut inside = false;
        let mut word = String::new();
        for c in expr.chars() {
            if c == '"' {
                assert!(!inside || !word.is_empty(), "empty phrase in {expr:?} for {query:?}");
                inside = !inside;
                word.clear();
            } else if inside {
                assert!(c.is_alphanumeric(), "{c:?} inside quotes of {expr:?} for {query:?}");
                word.push(c);
            } else {
                assert!(
                    matches!(c, '(' | ')' | ' ') || c.is_ascii_uppercase(),
                    "{c:?} outside quotes of {expr:?} for {query:?}"
                );
            }
        }
        assert!(!inside, "unbalanced quotes in {expr:?} for {query:?}");
    }

    #[test]
    fn a_secret_in_the_query_is_not_searched() {
        let q = text_queries(concat!("rollout token: ", "sk-", "abcdefghijklmnopqrstuvwx gradual"));
        let expr = q.strict.unwrap();
        assert!(!expr.contains("sk") && !expr.contains("abcdefgh"), "{expr}");
    }

    #[test]
    fn weak_below_three_strict_hits() {
        assert!(is_weak(2) && !is_weak(3));
    }
}
