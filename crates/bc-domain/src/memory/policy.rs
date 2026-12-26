//! Every tunable of recall, extraction and context in one place. The values
//! are the defaults; a measured change goes here only.

use std::time::Duration;

/// Text search: when the strict search (all the words) finds fewer than this,
/// the rest is filled with any keyword that is not a stopword.
pub const FILL_BELOW: usize = 5;
/// A search with fewer strict hits than this is weak: a model should look.
pub const WEAK_BELOW: usize = 3;
/// The most sentences of a request that are searched one by one.
pub const PHRASES_MAX: usize = 40;
/// How many results of the search of one sentence are considered.
pub const PHRASE_RESULTS: usize = 20;
/// The words that a memory shares with a sentence, if no memory has them all.
pub const PHRASE_WORDS: usize = 2;
/// How much of a sentence a memory has to match, by the weight of its words.
pub const PHRASE_MATCH: f64 = 0.3;
/// The most files noted for a memory.
pub const FILES_MAX: usize = 10;
/// The largest file that is noted, in bytes.
pub const FILE_BYTES: u64 = 1024 * 1024;
/// The most saved memories that are shown next to a proposal.
pub const SIMILAR_MAX: usize = 3;
/// The words that two memories about the same share, at least.
pub const SIMILAR_WORDS: usize = 2;
/// How much two memories about the same match, from 0 to 1, by the weight of
/// their words. Chosen with half of `similar.json` of the tests of the store,
/// and checked with the other half.
pub const SIMILAR_MATCH: f64 = 0.2;
/// How long a memory waits for its first use before it is one without use.
pub const UNUSED_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long the uses of the memories are kept.
pub const USES_KEPT: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// The largest project (memories) that a model reads as an index.
pub const INDEX_MAX: usize = 2500;
/// The most candidates a model reads when the project is above `INDEX_MAX`.
pub const CANDIDATE_MAX: usize = 50;
/// Characters of content shown per candidate.
pub const CANDIDATE_CHARS: usize = 200;
/// Characters of memory that a model reads in full.
pub const FULL_BUDGET: usize = 24_000;
/// Bounds the whole recall when better-code injects context on its own.
pub const AUTO_TIMEOUT: Duration = Duration::from_secs(12);
/// Bounds the whole recall of `bcode memory search`.
pub const EXPLICIT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long an answer of the model is reused for the same query and revision.
pub const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// How long a task waits for the search of its memories, once its session is
/// free.
pub const SESSION_TIMEOUT: Duration = Duration::from_secs(5);
/// Bounds one question for the keywords of some memories.
pub const KEYWORDS_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Characters of memory injected into a prompt (about 1,500 tokens).
pub const CONTEXT_BUDGET: usize = 6000;
/// The most memories that a search injects.
pub const CONTEXT_RESULTS: usize = 8;
/// The shortest run worth extracting from, in characters. A small change by a
/// real agent, with the reason for it, takes about 1200.
pub const MIN_TRANSCRIPT: usize = 800;
/// How much of the end of a run the extractor reads, in characters.
pub const EXTRACT_CHARS: usize = 12_000;
/// Extractions that run at once.
pub const EXTRACT_CONCURRENCY: usize = 2;
/// Bounds one extraction.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The most memories one codebase analysis may propose.
pub const SCAN_MAX: usize = 15;
/// The most memories one extraction may propose.
pub const EXTRACT_MAX: usize = 3;
