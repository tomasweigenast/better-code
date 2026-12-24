//! Inline Markdown: emphasis, code and links. A mark that never closes is
//! text, so any input gives valid HTML.

use super::escape;
use super::text::{hidden, literal, prose};

/// How far a search for the end of a mark looks. Keeps long lines cheap.
const WINDOW: usize = 1_000;
/// Emphasis inside emphasis, this deep or more, is text.
const MAX_DEPTH: u8 = 6;

#[derive(Clone, Copy, Default)]
pub(super) struct Ctx {
    /// Inside a mark already: the same tag is not opened again, as Telegram
    /// does not want `<b>` in `<b>`.
    pub bold: bool,
    italic: bool,
    strike: bool,
    /// Inside a link: no link in a link.
    pub link: bool,
    depth: u8,
}

impl Ctx {
    pub fn bold() -> Self {
        Self { bold: true, ..Self::default() }
    }
}

/// Markdown of one line or paragraph, as HTML.
pub(super) fn inline(src: &str, ctx: Ctx) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let step = match c {
            // An escaped punctuation mark is just that character.
            '\\' if chars.get(i + 1).is_some_and(char::is_ascii_punctuation) => {
                plain.push(chars[i + 1]);
                2
            }
            '`' => match code_span(&chars, i) {
                Some((html, end)) => {
                    flush(&mut plain, &mut out);
                    out.push_str(&html);
                    end - i
                }
                None => {
                    let run = run_len(&chars, i, '`');
                    plain.push_str(&"`".repeat(run));
                    run
                }
            },
            '[' if !ctx.link => match link(&chars, i, ctx, false) {
                Some((html, end)) => {
                    flush(&mut plain, &mut out);
                    out.push_str(&html);
                    end - i
                }
                None => {
                    plain.push(c);
                    1
                }
            },
            '!' if !ctx.link && chars.get(i + 1) == Some(&'[') => match link(&chars, i + 1, ctx, true) {
                Some((html, end)) => {
                    flush(&mut plain, &mut out);
                    out.push_str(&html);
                    end - i
                }
                None => {
                    plain.push(c);
                    1
                }
            },
            '*' | '_' | '~' => {
                let run = run_len(&chars, i, c);
                match emphasis(&chars, i, run, ctx) {
                    Some((html, end)) => {
                        flush(&mut plain, &mut out);
                        out.push_str(&html);
                        end - i
                    }
                    None => {
                        plain.push_str(&c.to_string().repeat(run));
                        run
                    }
                }
            }
            _ => {
                plain.push(c);
                1
            }
        };
        i += step;
    }
    flush(&mut plain, &mut out);
    out
}

/// What the bot writes itself: `**bold**` and `` `code` `` only, so that a
/// name can be shown in bold and nothing else is parsed.
pub(super) fn marks(src: &str, bold_ok: bool) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`'
            && let Some((html, end)) = code_span(&chars, i)
        {
            flush(&mut plain, &mut out);
            out.push_str(&html);
            i = end;
            continue;
        }
        if bold_ok
            && chars[i] == '*'
            && chars.get(i + 1) == Some(&'*')
            && let Some(close) =
                (i + 2..chars.len().saturating_sub(1)).find(|&j| chars[j] == '*' && chars[j + 1] == '*')
        {
            let inner: String = chars[i + 2..close].iter().collect();
            if !inner.trim().is_empty() {
                flush(&mut plain, &mut out);
                out.push_str(&format!("<b>{}</b>", marks(&inner, false)));
                i = close + 2;
                continue;
            }
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

fn flush(plain: &mut String, out: &mut String) {
    if !plain.is_empty() {
        out.push_str(&prose(plain));
        plain.clear();
    }
}

fn run_len(chars: &[char], i: usize, c: char) -> usize {
    chars[i..].iter().take_while(|&&x| x == c).count()
}

/// `*x*`, `**x**`, `~~x~~` and `_x_`, when the mark can open and close here.
/// Returns the HTML and the index after the closing mark.
fn emphasis(chars: &[char], i: usize, run: usize, ctx: Ctx) -> Option<(String, usize)> {
    let c = chars[i];
    let tag = match (c, run) {
        ('~', 2) => "s",
        ('*' | '_', 1) => "i",
        ('*' | '_', 2) => "b",
        _ => return None,
    };
    if ctx.depth >= MAX_DEPTH {
        return None;
    }
    let start = i + run;
    // A mark opens before a letter and closes after one, so `2 * 3` and
    // `snake_case` stay as they are.
    if chars.get(start).is_none_or(|next| next.is_whitespace()) {
        return None;
    }
    if c == '_' && i > 0 && chars[i - 1].is_alphanumeric() {
        return None;
    }
    let end = find_closer(chars, start, c, run)?;
    let inner: String = chars[start..end].iter().collect();
    let open = match tag {
        "b" => ctx.bold,
        "i" => ctx.italic,
        _ => ctx.strike,
    };
    let inner_ctx = Ctx {
        bold: ctx.bold || tag == "b",
        italic: ctx.italic || tag == "i",
        strike: ctx.strike || tag == "s",
        depth: ctx.depth + 1,
        ..ctx
    };
    let body = inline(&inner, inner_ctx);
    if body.is_empty() {
        return None;
    }
    let html = if open { body } else { format!("<{tag}>{body}</{tag}>") };
    Some((html, end + run))
}

/// The index where a run of `run` marks `c` closes the one that opened before
/// `from`. Code and escapes are skipped, and a run of another length is not it.
fn find_closer(chars: &[char], from: usize, c: char, run: usize) -> Option<usize> {
    let limit = chars.len().min(from + WINDOW);
    let mut j = from;
    while j < limit {
        match chars[j] {
            '\\' => j += 2,
            '`' => {
                let r = run_len(chars, j, '`');
                j = code_close(chars, j + r, r).map_or(j + r, |end| end + r);
            }
            d if d == c => {
                let r = run_len(chars, j, c);
                let after_letter = !chars[j - 1].is_whitespace();
                let before_letter = !(c == '_' && chars.get(j + r).is_some_and(|n| n.is_alphanumeric()));
                if r == run && j > from && after_letter && before_letter {
                    return Some(j);
                }
                j += r;
            }
            _ => j += 1,
        }
    }
    None
}

/// The index of a run of exactly `r` backticks after `from`.
fn code_close(chars: &[char], from: usize, r: usize) -> Option<usize> {
    let limit = chars.len().min(from + WINDOW);
    let mut j = from;
    while j < limit {
        if chars[j] == '`' {
            let rr = run_len(chars, j, '`');
            if rr == r {
                return Some(j);
            }
            j += rr;
        } else {
            j += 1;
        }
    }
    None
}

/// `` `code` `` at `i`, with its HTML and the index after it.
fn code_span(chars: &[char], i: usize) -> Option<(String, usize)> {
    let r = run_len(chars, i, '`');
    let end = code_close(chars, i + r, r)?;
    let mut content: String = chars[i + r..end].iter().collect();
    // One space on each side is only for the backticks: `` ` x ` `` is `x`.
    if content.len() > 2 && content.starts_with(' ') && content.ends_with(' ') {
        content = content[1..content.len() - 1].to_owned();
    }
    if content.trim().is_empty() {
        return None;
    }
    Some((format!("<code>{}</code>", literal(&content)), end + r))
}

/// The index of the bracket or parenthesis that closes the one at `open`.
fn matching(chars: &[char], from: usize, open: char, close: char) -> Option<usize> {
    let limit = chars.len().min(from + WINDOW);
    let mut depth = 0usize;
    let mut j = from;
    while j < limit {
        let d = chars[j];
        if d == '\\' {
            j += 2;
            continue;
        }
        if d == open {
            depth += 1;
        } else if d == close {
            if depth == 0 {
                return Some(j);
            }
            depth -= 1;
        }
        j += 1;
    }
    None
}

/// `[label](url)` at `open`, or `![label](url)` when `image`. Only http and
/// https links are links; the rest is shown as text with the address.
fn link(chars: &[char], open: usize, ctx: Ctx, image: bool) -> Option<(String, usize)> {
    let close = matching(chars, open + 1, '[', ']')?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let paren_end = matching(chars, close + 2, '(', ')')?;
    let label: String = chars[open + 1..close].iter().collect();
    let target: String = chars[close + 2..paren_end].iter().collect();
    let url = target.split_whitespace().next().unwrap_or_default().trim_matches(['<', '>']);
    let end = paren_end + 1;
    let label_ctx = Ctx { link: true, ..ctx };
    let label_html = if label.trim().is_empty() { String::new() } else { inline(&label, label_ctx) };

    if image {
        let shown = if label_html.is_empty() { "image".to_owned() } else { label_html };
        return Some((format!("[{shown}]"), end));
    }
    if is_web(url) {
        let shown = if label_html.is_empty() { literal(url) } else { label_html };
        return Some((format!(r#"<a href="{}">{shown}</a>"#, escape(url)), end));
    }
    let shown =
        if label_html.is_empty() { literal(&target) } else { format!("{label_html} ({})", literal(&target)) };
    Some((shown, end))
}

fn is_web(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && url.len() <= 2_000
        && url.chars().all(|c| !c.is_whitespace() && c != '"' && !hidden(c, false))
}
