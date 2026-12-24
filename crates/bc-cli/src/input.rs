//! What commands get: texts, ids, times, and where they run.

use std::borrow::Cow;
use std::io::{self, BufRead, IsTerminal, Read};
use std::path::Path;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use bc_proto::{AgentId, Origin};

/// How long the first byte of an input that nobody announced can take. Agents
/// often run commands with a pipe that stays open and never brings anything.
const FIRST_BYTE: Duration = Duration::from_secs(2);

pub fn origin(project: Option<String>) -> Result<Origin> {
    let directory = std::env::current_dir().context("the current directory is gone; go to another one")?;
    ensure!(directory.to_str().is_some(), "the name of {} is not UTF-8; rename it", directory.display());
    Ok(Origin { session: crate::hook::session(), agent: agent(), directory, project })
}

/// The agent that runs this, if it is one of ours.
pub fn agent() -> Option<AgentId> {
    std::env::var("BC_AGENT_ID").ok().filter(|id| !id.is_empty())
}

/// The words of a text, or the whole standard input for a lone `-`.
pub fn text(words: &[String]) -> Result<String> {
    if words == ["-"] { stdin() } else { Ok(words.join(" ")) }
}

/// Like [`text`], or what comes in the standard input without words. `missing`
/// is the error if there is nothing.
pub fn required(words: &[String], missing: &'static str) -> Result<String> {
    let text = if words.is_empty() { piped()?.unwrap_or_default() } else { text(words)? };
    let text = text.trim();
    ensure!(!text.is_empty(), missing);
    Ok(text.into())
}

/// The value of an option, which a lone `-` takes from the standard input.
pub fn value(text: String) -> Result<String> {
    if text == "-" { stdin() } else { Ok(text) }
}

/// A word of a command, as a shell has to get it.
pub fn word(text: &str) -> Cow<'_, str> {
    let plain = |c: char| c.is_alphanumeric() || "/._-+@:,=%".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.into()
    } else {
        format!("'{}'", text.replace('\'', r"'\''")).into()
    }
}

/// The standard input until its end.
pub fn stdin() -> Result<String> {
    let mut bytes = Vec::new();
    io::stdin().lock().read_to_end(&mut bytes).context("reading the standard input")?;
    utf8(bytes, "the standard input")
}

pub fn file(path: &Path) -> Result<String> {
    if path == Path::new("-") {
        return stdin();
    }
    let bytes = std::fs::read(path).with_context(|| format!("can't read {}", path.display()))?;
    utf8(bytes, &path.display().to_string())
}

fn utf8(bytes: Vec<u8>, name: &str) -> Result<String> {
    String::from_utf8(bytes).ok().with_context(|| format!("{name} is not UTF-8 text"))
}

/// The standard input if something comes in it. Doesn't wait for one that
/// brings nothing.
pub fn piped() -> Result<Option<String>> {
    if io::stdin().is_terminal() {
        return Ok(None);
    }
    let (tx, rx) = channel();
    thread::spawn(move || {
        // An error shows up again in the next read.
        let _ = io::stdin().lock().fill_buf();
        let _ = tx.send(None);
        let _ = tx.send(Some(stdin()));
    });
    if rx.recv_timeout(FIRST_BYTE).is_err() {
        return Ok(None);
    }
    let text = rx.recv()?.context("reading the standard input")??;
    Ok(Some(text).filter(|text| !text.trim().is_empty()))
}

/// Reads times like `90s` or `1h30m`.
pub fn duration(text: &str) -> Result<Duration, String> {
    let wrong = || "write it like 90s, 9m or 1h30m".to_owned();
    let (mut seconds, mut rest) = (0u64, text);
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit()).ok_or_else(wrong)?;
        let number: u64 = rest[..digits].parse().map_err(|_| wrong())?;
        let unit = match rest.as_bytes()[digits] {
            b'h' => 3600,
            b'm' => 60,
            b's' => 1,
            _ => return Err(wrong()),
        };
        seconds = number.checked_mul(unit).and_then(|n| n.checked_add(seconds)).ok_or_else(wrong)?;
        rest = &rest[digits + 1..];
    }
    // More than a year is a mistake, and too much for the clock.
    if text.is_empty() || seconds > 365 * 86400 { Err(wrong()) } else { Ok(Duration::from_secs(seconds)) }
}

pub fn question_id(text: &str) -> Result<i64, String> {
    id(text, 'q')
}

pub fn note_id(text: &str) -> Result<i64, String> {
    id(text, 'n')
}

/// The id of a risk, which is not the one of its note.
pub fn risk_id(text: &str) -> Result<String, String> {
    let digits = text.strip_prefix(['R', 'r']).filter(|digits| digits.len() == 6);
    match digits.is_some_and(|digits| digits.chars().all(|c| c.is_ascii_hexdigit())) {
        true => Ok(text.to_owned()),
        false => Err("a risk is an R and 6 digits, as in \"RISK R1a2b3c\"".into()),
    }
}

pub fn task_id(text: &str) -> Result<i64, String> {
    id(text, 't')
}

pub fn memory_id(text: &str) -> Result<i64, String> {
    id(text, 'm')
}

pub fn proposal_id(text: &str) -> Result<i64, String> {
    id(text, 'p')
}

/// Ids are shown with a letter that says what they are of, which is optional.
fn id(text: &str, letter: char) -> Result<i64, String> {
    let number = text.strip_prefix([letter, letter.to_ascii_uppercase()]).unwrap_or(text);
    let digits = number.bytes().all(|b| b.is_ascii_digit());
    number.parse().ok().filter(|_| digits).ok_or_else(|| format!("ids look like {letter}12"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        for (text, seconds) in [("0s", 0), ("90s", 90), ("9m", 540), ("1h30m", 5400), ("1h1m1s", 3661)] {
            assert_eq!(duration(text), Ok(Duration::from_secs(seconds)), "{text}");
        }
        for text in ["", "9", "m", "1h30", "-1s", "1.5m", "9 m", "1d", "9ñ", "99999999999999999999s", "9000h"]
        {
            assert!(duration(text).is_err(), "{text}");
        }
        assert!(duration("5000000000000000h").is_err());
    }

    #[test]
    fn words() {
        assert_eq!(word("api/src/a_1.rs"), "api/src/a_1.rs");
        assert_eq!(word("my file.rs"), "'my file.rs'");
        assert_eq!(word("it's$(x)"), r"'it'\''s$(x)'");
        assert_eq!(word(""), "''");
    }

    #[test]
    fn ids() {
        assert_eq!((question_id("q12"), question_id("12"), note_id("N3")), (Ok(12), Ok(12), Ok(3)));
        assert_eq!(task_id("t12"), Ok(12));
        for text in ["", "q", "n12", "q-1", "-1", "+1", "qq1", "q1x", "99999999999999999999"] {
            assert_eq!(question_id(text), Err("ids look like q12".into()), "{text}");
        }
    }

    #[test]
    fn files_must_be_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("brief.md");
        std::fs::write(&path, b"a\xff").unwrap();
        assert!(file(&path).unwrap_err().to_string().ends_with("brief.md is not UTF-8 text"));
        std::fs::write(&path, "ñ\n").unwrap();
        assert_eq!(file(&path).unwrap(), "ñ\n");
        assert!(file(&dir.path().join("nope")).unwrap_err().to_string().starts_with("can't read"));
    }
}
