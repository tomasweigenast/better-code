//! Text as Telegram reads it: escaped, with what a reader can't see made
//! visible, and measured in the units that Telegram counts.

use std::fmt::Write;

use super::escape;

/// Prose: emoji joiners stay, because they are what makes an emoji one.
pub(super) fn prose(text: &str) -> String {
    escape(&reveal(text, true))
}

/// Read exactly as it is, such as a command or code.
pub(super) fn literal(text: &str) -> String {
    escape(&reveal(text, false))
}

/// `text` with every character that a reader can't see shown as `⟨U+XXXX⟩`.
/// Tabs become spaces, and CRLF becomes LF.
pub(super) fn reveal(text: &str, is_prose: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if hidden(c, is_prose) => {
                let _ = write!(out, "⟨U+{:04X}⟩", c as u32);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Whether a reader can't see `c`, or it changes the text around it. Spaces
/// that look like others, and marks that change a letter, count only when
/// the text is read exactly as it is.
pub(super) fn hidden(c: char, is_prose: bool) -> bool {
    if c.is_control() {
        return c != '\n' && c != '\t';
    }
    let code = c as u32;
    let joiner = matches!(code, 0x200C | 0x200D);
    let invisible = matches!(
        code,
        0x00AD
            | 0x061C
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0xE0000..=0xE007F
    );
    if is_prose {
        return invisible && !joiner;
    }
    invisible
        || matches!(
            code,
            0x00A0
                | 0x1680
                | 0x2000..=0x200A
                | 0x2028
                | 0x2029
                | 0x202F
                | 0x205F
                | 0x3000
                | 0x0300..=0x036F
                | 0xFE00..=0xFE0F
                | 0xE0100..=0xE01EF
        )
}

/// The size in UTF-16 units of the HTML, tags included. Telegram counts only
/// the text, so this is never less than what it counts.
pub(super) fn units(html: &str) -> usize {
    html.chars().map(char::len_utf16).sum()
}

pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `max` characters; a cut ends in "…".
pub(super) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

enum Token<'a> {
    Tag { name: &'a str, closing: bool },
    Text,
}

/// The next token of `rest` and its length in bytes. Entities are one token.
fn next_token(rest: &str) -> (Token<'_>, usize) {
    if rest.starts_with('<')
        && let Some(end) = rest.find('>')
    {
        let inner = &rest[1..end];
        let closing = inner.starts_with('/');
        let name = inner.trim_start_matches('/').split([' ', '>']).next().unwrap_or_default();
        return (Token::Tag { name, closing }, end + 1);
    }
    if rest.starts_with('&')
        && let Some(end) = rest.find(';').filter(|end| *end <= 10)
    {
        return (Token::Text, end + 1);
    }
    let len = rest.chars().next().map_or(1, char::len_utf8);
    (Token::Text, len)
}

/// `html` cut to `budget` units, closed so that it is valid. It is the
/// answer when a card is already at the limit.
pub(super) fn truncate(html: &str, budget: usize) -> String {
    if units(html) <= budget {
        return html.to_owned();
    }
    let mut out = String::new();
    let mut open: Vec<&str> = vec![];
    let mut used = 0;
    let mut rest = html;
    while !rest.is_empty() {
        let (token, len) = next_token(rest);
        let raw = &rest[..len];
        let mut after = open.clone();
        if let Token::Tag { name, closing } = token {
            if closing {
                after.pop();
            } else {
                after.push(name);
            }
        }
        // The ellipsis and the closing tags of what stays open must fit too.
        let closing: usize = after.iter().map(|name| name.len() + 3).sum();
        if used + units(raw) + 1 + closing > budget {
            break;
        }
        used += units(raw);
        out.push_str(raw);
        open = after;
        rest = &rest[len..];
    }
    out.push('…');
    for name in open.iter().rev() {
        let _ = write!(out, "</{name}>");
    }
    out
}
