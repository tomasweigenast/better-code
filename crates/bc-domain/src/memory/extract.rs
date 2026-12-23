//! What a finished run must be before a model reads it for memories, and the
//! part of it that is read.

use super::policy::{EXTRACT_CHARS, MIN_TRANSCRIPT};
use crate::redact::redact;

/// Whether a run is long enough to be worth reading for memories.
pub fn worth_extracting(transcript: &str) -> bool {
    transcript.trim().chars().count() >= MIN_TRANSCRIPT
}

/// The end of a run that the extractor reads, redacted. It is redacted before
/// it is cut, so a secret cut in half cannot survive.
pub fn transcript_tail(transcript: &str) -> String {
    let clean = redact(transcript.trim());
    let total = clean.chars().count();
    if total <= EXTRACT_CHARS {
        return clean;
    }
    clean.chars().skip(total - EXTRACT_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cases of TestExtractionSkipsTrivialRuns in the Go version (the size rule).
    #[test]
    fn short_runs_are_not_worth_reading() {
        assert!(!worth_extracting("corto"));
        assert!(!worth_extracting(&" ".repeat(5000)));
        assert!(worth_extracting(&"texto de corrida ".repeat(200)));
    }

    #[test]
    fn only_the_end_is_read() {
        let text = format!("{}FIN", "a".repeat(20_000));
        let tail = transcript_tail(&text);
        assert_eq!(tail.chars().count(), EXTRACT_CHARS);
        assert!(tail.ends_with("FIN"));
    }

    #[test]
    fn a_secret_cut_by_the_window_does_not_survive() {
        // The window starts inside the secret. Cutting first would leave
        // "ord=hunter2", which no rule redacts.
        let text = format!("password=hunter2 {}", "a".repeat(11_990));
        let tail = transcript_tail(&text);
        assert!(!tail.contains("hunter2") && !tail.contains("password"), "{tail}");
    }

    #[test]
    fn short_text_is_redacted_whole() {
        assert_eq!(
            transcript_tail(concat!("  token: ", "sk-", "abcdefghijklmnopqrstuvwx  ")),
            "token: [REDACTED]"
        );
    }
}
