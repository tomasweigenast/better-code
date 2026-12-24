//! What a project remembers, and how it is found: the rules, without I/O.
//! `bc-store` keeps it, `bc-core` asks models and calls these functions.

mod context;
mod draft;
mod extract;
mod model;
mod policy;
mod similar;
mod text;
mod trust;

pub use context::{ContextItems, context_items};
pub use draft::{
    MAX_CONTENT, MAX_KEYWORDS, MAX_TITLE, MAX_TOPIC, apply, clean_draft, fit_keywords, kind_name,
    normalize_topic, parse_kind, title_key,
};
pub use extract::{transcript_tail, worth_extracting};
pub use model::{Mode, choose_mode, lines, merged, parse_keywords, parse_numbered, parse_picks, permutation};
pub use policy::*;
pub use similar::Similar;
pub use text::{Phrase, TextQueries, index_words, is_weak, phrase_match, phrases, text_queries, word_weight};
pub use trust::{is_unused, named_files};
