//! Test-only: a checker of the HTML that the bot sends, by the rules of
//! Telegram, and a small deterministic generator of hard inputs.

use super::LIMIT;
use super::text::{hidden, units};

/// The tags that Telegram takes, and the ones that the bot uses.
const TAGS: &[&str] = &["b", "i", "s", "code", "pre", "a", "blockquote"];

/// Whether `html` is valid by the rules of Telegram. Returns the text that a
/// reader sees.
pub fn check(html: &str) -> Result<String, String> {
    let mut stack: Vec<String> = vec![];
    let mut visible = String::new();
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let end = rest.find('>').ok_or("a '<' without its '>'")?;
            let inner = &rest[1..end];
            rest = &rest[end + 1..];
            if let Some(name) = inner.strip_prefix('/') {
                if stack.pop().as_deref() != Some(name) {
                    return Err(format!("</{name}> does not close the last tag in {html}"));
                }
            } else {
                let (name, attrs) = inner.split_once(' ').unwrap_or((inner, ""));
                open_ok(&stack, name, attrs)?;
                stack.push(name.to_owned());
            }
        } else if c == '&' {
            let end = rest.find(';').filter(|end| *end <= 10).ok_or("a '&' that is not an entity")?;
            let ch = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                other => return Err(format!("the entity &{other}; is not supported")),
            };
            visible.push(ch);
            rest = &rest[end + 1..];
        } else if c == '>' {
            return Err("a '>' that is not escaped".into());
        } else {
            let literal = stack.iter().any(|name| name == "pre" || name == "code");
            if c != '\n' && (c.is_control() || hidden(c, !literal)) {
                return Err(format!("the character U+{:04X} is hidden", c as u32));
            }
            visible.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if let Some(open) = stack.last() {
        return Err(format!("<{open}> is never closed"));
    }
    Ok(visible)
}

fn open_ok(stack: &[String], name: &str, attrs: &str) -> Result<(), String> {
    if !TAGS.contains(&name) {
        return Err(format!("<{name}> is not a tag that the bot may send"));
    }
    if stack.iter().any(|open| open == name) {
        return Err(format!("<{name}> is nested in itself"));
    }
    let literal = stack.iter().any(|open| open == "pre" || open == "code");
    let code_in_pre = name == "code" && stack.last().is_some_and(|open| open == "pre");
    if literal && !code_in_pre {
        return Err(format!("<{name}> inside code or pre"));
    }
    match name {
        "a" => {
            let url = attrs.strip_prefix("href=\"").and_then(|a| a.strip_suffix('"'));
            let ok = url.is_some_and(|url| {
                let lower = url.to_ascii_lowercase();
                (lower.starts_with("https://") || lower.starts_with("http://"))
                    && !url.contains(['<', '>', '"'])
            });
            if !ok {
                return Err(format!("a link with {attrs:?}"));
            }
        }
        "code" if !attrs.is_empty() => {
            let lang = attrs.strip_prefix("class=\"language-").and_then(|a| a.strip_suffix('"'));
            if !code_in_pre
                || !lang.is_some_and(|l| {
                    !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || "+#._-".contains(c))
                })
            {
                return Err(format!("code with {attrs:?}"));
            }
        }
        _ if !attrs.is_empty() => return Err(format!("<{name}> with attributes {attrs:?}")),
        _ => {}
    }
    Ok(())
}

/// Asserts that `html` is one message: valid, with text, and within the
/// limits of Telegram and of the bot.
pub fn check_message(html: &str) {
    let visible = check(html).unwrap_or_else(|e| panic!("invalid HTML: {e}\n{html}"));
    assert!(!visible.trim().is_empty(), "a message without text: {html:?}");
    assert!(visible.encode_utf16().count() <= 4096, "more than 4096 units: {html:?}");
    assert!(units(html) <= LIMIT, "over the limit of the bot: {} units", units(html));
}

/// A generator that always gives the same inputs: the tests are the same on
/// every run and every machine.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

/// Pieces of Markdown and of trouble: marks that never close, tags, bidi
/// overrides, zero-width characters, emoji with joiners, and NUL.
pub const PIECES: &[&str] = &[
    "```",
    "```rust",
    "~~~",
    "`",
    "``",
    "**",
    "*",
    "_",
    "__",
    "~~",
    "\n",
    "\n\n",
    "- ",
    "* ",
    "+ ",
    "1. ",
    "2) ",
    "  ",
    "    ",
    "> ",
    "# ",
    "## ",
    "---",
    "***",
    "| ",
    " | ",
    "|---|",
    ":--:",
    "\\",
    "\\*",
    "\\|",
    "[a](https://x.y/z)",
    "[b](javascript:alert(1))",
    "[c]( https://ok.example \"t\" )",
    "![i](https://x)",
    "<b>",
    "</i>",
    "&",
    "&amp;",
    "<",
    ">",
    "\"",
    "snake_case_name",
    "2 * 3 * 4",
    "**/*.rs",
    "é",
    "😀",
    "👨\u{200d}👩",
    "\u{202e}",
    "\u{200b}",
    "\u{0}",
    "\r",
    "\t",
    "x",
    "cargo test",
    "[ ] ",
    "[x] ",
    "\u{0301}",
    "\u{fe0f}",
    "\u{00a0}",
    "Ω",
    "中文",
    "| a | b |",
    "| --- | :-: |",
    "| 1 | 2 |",
    "#",
    "1.",
    "-",
];

/// Markdown made of `pieces` random pieces.
pub fn random_markdown(rng: &mut Rng, pieces: usize) -> String {
    (0..pieces).map(|_| rng.pick(PIECES)).collect()
}

/// Plain text of `len` random characters, including the hard ones.
pub fn random_text(rng: &mut Rng, len: usize) -> String {
    let pool: Vec<char> =
        "ab c.,;:!?<>&\"'\\`*_~#|[]()-=+\n\t😀é中\u{202e}\u{200b}\u{0301}\u{fe0f}".chars().collect();
    (0..len).map(|_| pool[rng.below(pool.len())]).collect()
}
