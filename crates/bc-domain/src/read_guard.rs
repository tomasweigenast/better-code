//! Which files Claude Code is about to read whole. Any doubt lets it.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::paths::absolute;

/// Files that are not read as lines.
const BINARY: [&str; 15] = [
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "pdf", "zip", "gz", "tar", "woff", "woff2", "ttf",
    "otf",
];

/// The files of a tool call that it would read without a limit, or with one of
/// more than `max` lines. Only text files inside `roots`.
pub fn files(tool: &str, input: &Value, cwd: &Path, roots: &[&Path], max: usize) -> Vec<PathBuf> {
    let files = match tool {
        "Read" if lines(&input["limit"]).is_some_and(|limit| limit <= max) => vec![],
        "Read" => input["file_path"].as_str().map(str::to_owned).into_iter().collect(),
        "Bash" => input["command"].as_str().map(|command| shown(command, max)).unwrap_or_default(),
        _ => vec![],
    };
    let files = files.into_iter().filter(|file| !file.is_empty()).map(|file| absolute(cwd, &file));
    files.filter(|file| roots.iter().any(|root| file.starts_with(root)) && !is_binary(file)).collect()
}

/// Whether there are more than `max` lines.
pub fn is_long(mut text: impl BufRead, max: usize) -> bool {
    let mut lines = 0;
    let mut unterminated = false;
    loop {
        let bytes = match text.fill_buf() {
            Ok([]) => return unterminated && lines == max,
            Ok(bytes) => bytes,
            Err(_) => return false,
        };
        lines += bytes.iter().filter(|b| **b == b'\n').count();
        if lines > max {
            return true;
        }
        unterminated = bytes.last() != Some(&b'\n');
        let length = bytes.len();
        text.consume(length);
    }
}

fn lines(limit: &Value) -> Option<usize> {
    let whole = |text: &str| text.parse::<i64>().ok().map(|limit| limit as f64);
    let limit = limit.as_f64().or_else(|| whole(limit.as_str()?))?;
    Some(limit.max(0.) as usize)
}

fn is_binary(file: &Path) -> bool {
    let extension = file.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    BINARY.contains(&extension.as_str())
}

/// The files that a command only shows, with more than `max` lines or without
/// a limit.
fn shown(command: &str, max: usize) -> Vec<String> {
    if command.contains(|c| "|&;<>()$`*?[]{}\n\\".contains(c)) {
        return vec![];
    }
    let Some(words) = split(command) else { return vec![] };
    let Some((program, arguments)) = words.split_first() else { return vec![] };
    match program.rsplit('/').next().unwrap_or_default() {
        "cat" | "less" | "more" => arguments.iter().filter(|a| !a.starts_with('-')).cloned().collect(),
        "head" | "tail" => head(arguments, max).unwrap_or_default(),
        _ => vec![],
    }
}

/// The same for the arguments of `head` and `tail`. None if it is not clear.
fn head(arguments: &[String], max: usize) -> Option<Vec<String>> {
    let mut files = vec![];
    let mut limit = Some(10);
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        // From a line to the end has no limit, and neither has what is odd.
        let count = |text: &str| text.parse().ok().filter(|_: &usize| !text.starts_with('+'));
        if argument == "-n" || argument == "--lines" {
            limit = count(arguments.next()?);
        } else if let Some(text) = argument.strip_prefix("--lines=").or(argument.strip_prefix("-n")) {
            limit = count(text);
        } else if let Some(text) = argument.strip_prefix('-') {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            limit = count(text);
        } else {
            files.push(argument.clone());
        }
    }
    limit.is_none_or(|limit| limit > max).then_some(files)
}

/// The words of a command with simple quotes. None if one is not closed.
fn split(command: &str) -> Option<Vec<String>> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in command.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c == ' ' || c == '\t' => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn guarded(tool: &str, input: Value) -> Vec<String> {
        let roots = [Path::new("/w/api"), Path::new("/w/web")];
        let files = files(tool, &input, Path::new("/w/api"), &roots, 100);
        files.iter().map(|file| file.display().to_string()).collect()
    }

    #[test]
    fn reads_without_a_limit() {
        let read = |input| guarded("Read", input);
        assert_eq!(read(json!({"file_path": "/w/api/a.rs"})), ["/w/api/a.rs"]);
        assert_eq!(read(json!({"file_path": "/w/web/a.ts", "limit": 101})), ["/w/web/a.ts"]);
        assert_eq!(read(json!({"file_path": "a.rs", "limit": null})), ["/w/api/a.rs"]);
        assert_eq!(read(json!({"file_path": "/w/api/src/../a.rs"})), ["/w/api/a.rs"]);
        for odd in ["NaN", "1.5", " 50", "", "all"] {
            assert_eq!(read(json!({"file_path": "a.rs", "limit": odd})), ["/w/api/a.rs"], "{odd:?}");
        }
        for fine in [
            json!({"file_path": "/w/api/a.rs", "limit": 100}),
            json!({"file_path": "/w/api/a.rs", "limit": "50"}),
            json!({"file_path": "/etc/hosts"}),
            json!({"file_path": "/w/api/../../etc/hosts"}),
            json!({"file_path": "/w/api2/a.rs"}),
            json!({"file_path": "/w/api/a.PNG"}),
            json!({"file_path": ""}),
            json!({}),
        ] {
            assert_eq!(read(fine.clone()), Vec::<String>::new(), "{fine}");
        }
        assert_eq!(guarded("Write", json!({"file_path": "/w/api/a.rs"})), Vec::<String>::new());
    }

    #[test]
    fn commands_that_show_a_file() {
        let bash = |command: &str| guarded("Bash", json!({"command": command}));
        assert_eq!(bash("cat a.rs"), ["/w/api/a.rs"]);
        assert_eq!(bash("/bin/cat -n 'a b.rs' c.rs"), ["/w/api/a b.rs", "/w/api/c.rs"]);
        assert_eq!(bash("less \"/w/web/x.ts\""), ["/w/web/x.ts"]);
        for all in [
            "cat a.rs",
            "cat src/../a.rs",
            "less a.rs",
            "more a.rs",
            "head -n 1000 a.rs",
            "head -99999999999999999999 a.rs",
            "head -n 500 a.rs",
            "head -500 a.rs",
            "tail --lines=500 a.rs",
            "tail -n +1 a.rs",
            "tail -n500 a.rs",
        ] {
            assert_eq!(bash(all), ["/w/api/a.rs"], "{all}");
        }
        for fine in [
            "head a.rs",
            "head -n 50 a.rs",
            "head -50 a.rs",
            "tail -f a.rs",
            "head -n",
            "cat a.rs | grep x",
            "cat a.rs > b.rs",
            "cat *.rs",
            "cat 'a.rs",
            "cat",
            "",
            "rg x a.rs",
            "cat /etc/hosts",
        ] {
            assert_eq!(bash(fine), Vec::<String>::new(), "{fine}");
        }
    }

    #[test]
    fn counts_lines() {
        assert!(!is_long("a\nb\n".as_bytes(), 2));
        assert!(!is_long("a\nb".as_bytes(), 2));
        assert!(is_long("a\nb\nc".as_bytes(), 2));
        assert!(is_long("a\nb\nc\n".as_bytes(), 2));
        assert!(!is_long("".as_bytes(), 0));
        assert!(is_long(std::io::BufReader::with_capacity(3, "x\n".repeat(50).as_bytes()), 49));
    }
}
