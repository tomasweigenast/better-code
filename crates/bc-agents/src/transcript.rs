//! Turning what agents report into transcript entries.

use std::borrow::Cow;

use bc_proto::{Entry, What};
use serde_json::Value;

/// The most that is kept of the input or the output of a tool.
pub(crate) const TOOL_MAX: usize = 64 << 10;

/// The start of `text` that fits in `max` bytes, without breaking a character.
pub(crate) fn head(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// The end of `text` that fits in `max` bytes, without breaking a character.
pub(crate) fn tail(text: &str, max: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(max))..]
}

/// Cuts `text` at [`TOOL_MAX`] and marks it.
pub(crate) fn cut(text: &str) -> String {
    if text.len() <= TOOL_MAX { text.to_owned() } else { format!("{}\n…", head(text, TOOL_MAX)) }
}

/// A line of an agent, which is not always UTF-8.
pub(crate) fn json(line: &[u8]) -> Option<Value> {
    let line = line.trim_ascii();
    if !line.starts_with(b"{") {
        return None;
    }
    serde_json::from_str(&String::from_utf8_lossy(line)).ok()
}

/// The text at a JSON pointer, empty if there is none.
pub(crate) fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or_default()
}

/// The text blocks of a list like `[{"type": "text", "text": "…"}]`.
pub(crate) fn texts(blocks: Option<&Value>) -> impl Iterator<Item = &str> {
    blocks
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|block| text(block, "/type") == "text")
        .map(|block| text(block, "/text"))
}

/// A tool call as an entry, with its most telling input.
pub(crate) fn tool(id: &str, name: &str, input: &Value) -> What {
    let telling = ["command", "file_path", "path", "pattern", "url", "description", "prompt"]
        .iter()
        .find_map(|key| input.get(key)?.as_str().filter(|s| !s.is_empty()));
    let input = match (telling, input) {
        (Some(text), _) => cut(text),
        (None, Value::Null) => String::new(),
        (None, Value::Object(fields)) if fields.is_empty() => String::new(),
        (None, input) => cut(&input.to_string()),
    };
    let summary = telling.map(summary).unwrap_or_default();
    What::Tool { id: id.to_owned(), name: name.to_owned(), summary, input }
}

/// One short line.
pub(crate) fn summary(text: &str) -> String {
    const MAX: usize = 140;
    // Enough to fill it: the text may be a whole file.
    let line = head(text, 8 * MAX).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.len() <= MAX { line } else { format!("{}…", head(&line, MAX - '…'.len_utf8())) }
}

/// An entry as text for a terminal, with its line end. Empty for the results
/// of tools: they are long, and the agent says what matters.
pub fn plain(entry: &Entry) -> String {
    match &entry.what {
        What::Note { text } => format!("\n[bcode] {text}\n"),
        What::Phase { text } => format!("\n[bcode] ── {text} ──\n"),
        What::Brief { role, text } => {
            let text = text.trim_end().replace('\n', "\n  │ ");
            format!("\n[bcode] brief ({role}):\n  │ {text}\n[bcode] ─────\n")
        }
        What::Text { text } => format!("{text}\n"),
        What::Tool { name, summary, .. } => format!("  → {}\n", tool_line(name, summary)),
        What::ToolResult { .. } => String::new(),
        What::Output { text } => text.clone(),
    }
}

pub(crate) fn tool_line<'a>(name: &'a str, summary: &'a str) -> Cow<'a, str> {
    match (name, summary) {
        (name, "") => name.into(),
        ("", summary) => summary.into(),
        (name, summary) => format!("{name}: {summary}").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cuts_between_characters() {
        let text = "ñ".repeat(TOOL_MAX);
        let short = cut(&format!("a{text}"));
        assert!(short.ends_with("ñ\n…") && short.len() <= TOOL_MAX + 4);
        assert_eq!(cut("short"), "short");
        assert_eq!(tail("añb", 2), "b");
        assert_eq!(tail("añb", 9), "añb");
        assert_eq!(head("añb", 2), "a");
    }

    #[test]
    fn summarizes_tool_calls() {
        let call = |input: Value| match tool("1", "Bash", &input) {
            What::Tool { summary, input, .. } => (summary, input),
            other => panic!("{other:?}"),
        };
        let command = "go   test\n ./...";
        assert_eq!(call(json!({"command": command, "path": "x"})), ("go test ./...".into(), command.into()));
        assert_eq!(call(json!({"n": 1})), (String::new(), r#"{"n":1}"#.into()));
        assert_eq!(call(json!({})), Default::default());
        assert_eq!(call(Value::Null), Default::default());
        let (summary, input) = call(json!({"command": "ñ".repeat(500)}));
        assert!(summary.len() <= 140 && summary.ends_with("ñ…"));
        assert_eq!(input.len(), 1000);
    }

    #[test]
    fn plain_text() {
        let text = |what| plain(&Entry { at: 0, what });
        assert_eq!(text(What::Phase { text: "review".into() }), "\n[bcode] ── review ──\n");
        assert_eq!(
            text(What::Brief { role: "implement".into(), text: "a\nb\n".into() }),
            "\n[bcode] brief (implement):\n  │ a\n  │ b\n[bcode] ─────\n"
        );
        assert_eq!(text(tool("1", "Bash", &json!({"command": "ls"}))), "  → Bash: ls\n");
        assert_eq!(text(tool("1", "TodoWrite", &json!({"n": 1}))), "  → TodoWrite\n");
        assert_eq!(text(What::ToolResult { id: "1".into(), output: "x".into(), error: false }), "");
        assert_eq!(text(What::Output { text: "half a li".into() }), "half a li");
    }
}
