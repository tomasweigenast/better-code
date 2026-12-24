//! Markdown from Claude, as the HTML of Telegram. Each message is valid by
//! itself and fits in the limit. What does not fit is cut between blocks,
//! then between lines, then in words, and a code block is closed and reopened
//! with its language.

use super::inline::{Ctx, inline};
use super::text::{literal, reveal, truncate, units};
use super::{LIMIT, escape};

/// A split this deep means that the text is odd; it is then cut by force.
const MAX_DEPTH: usize = 64;
/// The line of a rule, as shown.
const RULE: &str = "──────────";
/// Tables up to this wide, in a monospace block, fit a phone.
const TABLE_WIDTH: usize = 40;

/// The Markdown of a whole text, in as many messages as it takes.
pub(super) fn markdown(text: &str) -> Vec<String> {
    if text.trim().is_empty() {
        return vec![];
    }
    let mut pieces = vec![];
    for chunk in chunks(&lines_of(text)) {
        pieces.extend(fit(chunk, 0));
    }
    pack(pieces)
}

/// Markdown as one HTML, with no limit. For what is measured by the caller.
pub(super) fn render_all(text: &str) -> String {
    render(&lines_of(text), false)
}

fn lines_of(text: &str) -> Vec<String> {
    text.replace('\t', "    ").lines().map(str::to_owned).collect()
}

/// Blocks separated by blank lines, outside fenced code. Each one can be
/// rendered alone.
fn chunks(lines: &[String]) -> Vec<Vec<String>> {
    let mut out = vec![];
    let mut cur: Vec<String> = vec![];
    let mut fence = None;
    for line in lines {
        if fence.is_none() && line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        fence = next_fence(fence, line);
        cur.push(line.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The HTML of `lines`, in as many pieces as the limit asks for.
fn fit(lines: Vec<String>, depth: usize) -> Vec<String> {
    let html = render(&lines, false);
    if html.is_empty() {
        return vec![];
    }
    if units(&html) <= LIMIT {
        return vec![html];
    }
    if depth >= MAX_DEPTH {
        return vec![truncate(&html, LIMIT)];
    }
    match bisect(lines) {
        Some((first, second)) => {
            let mut out = fit(first, depth + 1);
            out.extend(fit(second, depth + 1));
            out
        }
        None => vec![truncate(&html, LIMIT)],
    }
}

/// Two non-empty parts of `lines`, each starting outside a fence. Cuts between
/// lines when the lines are balanced; otherwise it cuts the longest line.
fn bisect(mut lines: Vec<String>) -> Option<(Vec<String>, Vec<String>)> {
    let weights: Vec<usize> = lines.iter().map(|line| line.chars().count() + 1).collect();
    let total: usize = weights.iter().sum();
    let (longest, &most) = weights.iter().enumerate().max_by_key(|(_, weight)| **weight)?;
    if lines.len() >= 2 && most * 2 <= total {
        let mut k = 1;
        let mut acc = weights[0];
        while k < lines.len() - 1 && acc * 2 < total {
            acc += weights[k];
            k += 1;
        }
        // A fence that opens the first line needs its body after it.
        if k >= 2 {
            return Some(cut(&lines, k));
        }
    }
    let (left, right) = split_text(&lines[longest])?;
    lines.splice(longest..=longest, [left, right]);
    Some(cut(&lines, longest + 1))
}

/// Cuts `lines` before `k`. If a fence is open there, it is closed at the end
/// of the first part and opened again at the start of the second.
fn cut(lines: &[String], k: usize) -> (Vec<String>, Vec<String>) {
    let mut first = lines[..k].to_vec();
    let mut second = lines[k..].to_vec();
    if let Some(fence) = fence_at_end(&first) {
        first.push(fence.closer());
        second.insert(0, fence.opener);
    }
    (first, second)
}

/// Cuts a line in two, at a space near the middle if there is one.
fn split_text(text: &str) -> Option<(String, String)> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n < 2 {
        return None;
    }
    let mid = n / 2;
    let space = (1..n - 1).filter(|&p| chars[p].is_whitespace()).min_by_key(|&p| p.abs_diff(mid));
    let at = match space {
        Some(p) if p.abs_diff(mid) <= n / 4 => p,
        _ => mid,
    };
    let skip = usize::from(chars[at].is_whitespace());
    let left: String = chars[..at].iter().collect();
    let right: String = chars[at + skip..].iter().collect();
    Some((left, right))
}

/// Joins pieces into as few messages as possible, in order.
fn pack(pieces: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut cur_units = 0;
    for piece in pieces {
        let piece_units = units(&piece);
        if !cur.is_empty() && cur_units + 2 + piece_units <= LIMIT {
            cur.push_str("\n\n");
            cur.push_str(&piece);
            cur_units += 2 + piece_units;
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur = piece;
            cur_units = piece_units;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A fence that is open: the line that opened it and what closes it.
#[derive(Clone)]
struct Fence {
    ch: char,
    len: usize,
    opener: String,
}

impl Fence {
    fn closer(&self) -> String {
        self.ch.to_string().repeat(self.len)
    }
}

fn opens(line: &str) -> Option<Fence> {
    let t = line.trim_start();
    let ch = t.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = t.chars().take_while(|c| *c == ch).count();
    if len < 3 || (ch == '`' && t[len..].contains('`')) {
        return None;
    }
    Some(Fence { ch, len, opener: line.to_owned() })
}

fn closes(fence: &Fence, line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= fence.len && t.chars().all(|c| c == fence.ch)
}

fn next_fence(state: Option<Fence>, line: &str) -> Option<Fence> {
    match state {
        None => opens(line),
        Some(fence) if closes(&fence, line) => None,
        Some(fence) => Some(fence),
    }
}

fn fence_at_end(lines: &[String]) -> Option<Fence> {
    lines.iter().fold(None, |state, line| next_fence(state, line))
}

/// The language of a fence, if it is a plain word.
fn lang(opener: &str) -> Option<String> {
    let info = opener.trim().trim_start_matches(['`', '~']).trim();
    let word = info.split_whitespace().next()?;
    let word: String =
        word.chars().take(24).filter(|c| c.is_ascii_alphanumeric() || "+#._-".contains(*c)).collect();
    (!word.is_empty()).then_some(word)
}

/// Blocks of `lines`, joined. In a quote there are no quotes inside.
fn render(lines: &[String], in_quote: bool) -> String {
    let mut blocks: Vec<String> = vec![];
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].as_str();
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        let (html, next) = if let Some(fence) = opens(line) {
            code(lines, i, &fence)
        } else if let Some(text) = heading(line) {
            (format!("<b>{}</b>", inline(text, Ctx::bold())), i + 1)
        } else if is_rule(line) {
            (RULE.to_owned(), i + 1)
        } else if !in_quote && line.trim_start().starts_with('>') {
            quote(lines, i)
        } else if table_start(lines, i) {
            table(lines, i)
        } else if marker(line).is_some() {
            list(lines, i)
        } else {
            paragraph(lines, i)
        };
        if !html.is_empty() {
            blocks.push(html);
        }
        i = next;
    }
    blocks.join("\n\n")
}

fn code(lines: &[String], i: usize, fence: &Fence) -> (String, usize) {
    let mut body = vec![];
    let mut j = i + 1;
    while j < lines.len() && !closes(fence, &lines[j]) {
        body.push(lines[j].as_str());
        j += 1;
    }
    let text = body.join("\n");
    let text = text.trim_end();
    if text.trim().is_empty() {
        return (String::new(), j + 1);
    }
    let html = match lang(&fence.opener) {
        Some(lang) => format!(r#"<pre><code class="language-{lang}">{}</code></pre>"#, literal(text)),
        None => format!("<pre>{}</pre>", literal(text)),
    };
    (html, j + 1)
}

fn quote(lines: &[String], i: usize) -> (String, usize) {
    let mut inner = vec![];
    let mut j = i;
    while j < lines.len() && lines[j].trim_start().starts_with('>') {
        let t = lines[j].trim_start().strip_prefix('>').unwrap_or_default();
        inner.push(t.strip_prefix(' ').unwrap_or(t).to_owned());
        j += 1;
    }
    let html = render(&inner, true);
    if html.is_empty() {
        return (String::new(), j);
    }
    (format!("<blockquote>{html}</blockquote>"), j)
}

/// The text of `#` to `######` headings. None for an empty one.
fn heading(line: &str) -> Option<&str> {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &t[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim_end();
    (!text.is_empty()).then_some(text)
}

/// `---`, `***` or `___` on their own.
fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && ['-', '*', '_'].iter().any(|&m| t.chars().all(|c| c == m))
}

/// Whether a line starts a block that ends a paragraph or a list.
fn block_start(line: &str) -> bool {
    opens(line).is_some()
        || heading(line).is_some()
        || is_rule(line)
        || line.trim_start().starts_with('>')
        || marker(line).is_some()
}

fn paragraph(lines: &[String], i: usize) -> (String, usize) {
    let mut j = i + 1;
    while j < lines.len() && !lines[j].trim().is_empty() && !block_start(&lines[j]) && !table_start(lines, j)
    {
        j += 1;
    }
    (inline(&lines[i..j].join("\n"), Ctx::default()), j)
}

/// A list marker, and what the item says.
struct Marker {
    indent: usize,
    /// The number of an ordered item; None for a bullet.
    number: Option<u64>,
    /// Whether it is a task, and whether it is done.
    task: Option<bool>,
    text: String,
}

fn marker(line: &str) -> Option<Marker> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    let (number, rest) = if let Some(rest) = t.strip_prefix(['-', '*', '+']) {
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        (None, rest)
    } else {
        let digits = t.chars().take_while(char::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        let rest = t[digits..].strip_prefix(['.', ')'])?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        (Some(t[..digits].parse().ok()?), rest)
    };
    let rest = rest.trim_start();
    let (task, text) = if let Some(text) = rest.strip_prefix("[ ]") {
        (Some(false), text.trim_start())
    } else if let Some(text) = rest.strip_prefix("[x]").or_else(|| rest.strip_prefix("[X]")) {
        (Some(true), text.trim_start())
    } else {
        (None, rest)
    };
    Some(Marker { indent, number, task, text: text.to_owned() })
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

struct Item {
    depth: usize,
    label: String,
    text: String,
}

/// A list, nested by indentation. Lines that go on an item are kept with it.
fn list(lines: &[String], i: usize) -> (String, usize) {
    let mut items: Vec<Item> = vec![];
    // The indent of each open level, and the number the next item of it gets.
    let mut levels: Vec<usize> = vec![];
    let mut ordered_levels: Vec<bool> = vec![];
    let mut next_number: Vec<u64> = vec![];
    let mut indent = 0;
    let mut j = i;
    let mut after_blank = false;
    while j < lines.len() {
        let line = lines[j].as_str();
        if line.trim().is_empty() {
            // A blank line ends the list unless the list goes on after it.
            let Some(next) = lines[j + 1..].iter().find(|l| !l.trim().is_empty()) else { break };
            if marker(next).is_none() && indent_of(next) <= indent {
                break;
            }
            after_blank = true;
            j += 1;
            continue;
        }
        if let Some(m) = marker(line) {
            while levels.last().is_some_and(|&top| top > m.indent) {
                levels.pop();
                ordered_levels.pop();
                next_number.pop();
            }
            // A bullet after a number at the same indent starts another list.
            if levels.last() == Some(&m.indent) && ordered_levels.last() != Some(&m.number.is_some()) {
                levels.pop();
                ordered_levels.pop();
                next_number.pop();
            }
            let fresh = levels.last() != Some(&m.indent);
            if fresh {
                levels.push(m.indent);
                ordered_levels.push(m.number.is_some());
                next_number.push(m.number.unwrap_or(1));
            }
            let depth = levels.len() - 1;
            let number = next_number[depth];
            next_number[depth] = number + 1;
            let label = match (m.task, m.number) {
                (Some(true), _) => "☑".to_owned(),
                (Some(false), _) => "☐".to_owned(),
                (None, Some(_)) => format!("{number}."),
                (None, None) => ["•", "◦", "▪"][depth.min(2)].to_owned(),
            };
            items.push(Item { depth, label, text: m.text });
            indent = m.indent;
            after_blank = false;
            j += 1;
            continue;
        }
        if block_start(line) || items.is_empty() || (after_blank && indent_of(line) <= indent) {
            break;
        }
        if let Some(item) = items.last_mut() {
            item.text.push('\n');
            item.text.push_str(line.trim());
        }
        after_blank = false;
        j += 1;
    }
    let html: Vec<String> = items
        .iter()
        .map(|item| {
            let pad = "  ".repeat(item.depth);
            let body = inline(&item.text, Ctx::default());
            if body.is_empty() {
                format!("{pad}{}", item.label)
            } else {
                format!("{pad}{} {body}", item.label)
            }
        })
        .collect();
    (html.join("\n"), j)
}

/// The cells of a table row. `\|` is a bar in a cell.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').filter(|s| !s.ends_with('\\')).unwrap_or(t);
    let mut out = vec![];
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => out.push(std::mem::take(&mut cur).trim().to_owned()),
            _ => cur.push(c),
        }
    }
    out.push(cur.trim().to_owned());
    out
}

fn is_delimiter(line: &str) -> bool {
    let cs = cells(line);
    !cs.is_empty()
        && cs.iter().all(|cell| {
            let c = cell.strip_prefix(':').unwrap_or(cell);
            let c = c.strip_suffix(':').unwrap_or(c);
            !c.is_empty() && c.chars().all(|x| x == '-')
        })
}

fn table_start(lines: &[String], i: usize) -> bool {
    lines[i].contains('|')
        && lines
            .get(i + 1)
            .is_some_and(|next| is_delimiter(next) && cells(next).len() == cells(&lines[i]).len())
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

/// A table: aligned monospace when it fits a phone, otherwise one line per row.
fn table(lines: &[String], i: usize) -> (String, usize) {
    let header = cells(&lines[i]);
    let cols = header.len();
    let aligns: Vec<Align> = cells(&lines[i + 1])
        .iter()
        .map(|cell| match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        })
        .collect();
    let mut rows: Vec<Vec<String>> = vec![];
    let mut j = i + 2;
    while j < lines.len() && lines[j].contains('|') && !lines[j].trim().is_empty() && !block_start(&lines[j])
    {
        let mut row = cells(&lines[j]);
        row.resize(cols, String::new());
        row.truncate(cols);
        rows.push(row);
        j += 1;
    }
    let mut grid = vec![header.clone()];
    grid.extend(rows.iter().cloned());
    let shown: Vec<Vec<String>> =
        grid.iter().map(|row| row.iter().map(|cell| reveal(cell, false)).collect()).collect();
    let widths: Vec<usize> =
        (0..cols).map(|c| shown.iter().map(|row| row[c].chars().count()).max().unwrap_or(0).max(1)).collect();
    let total = widths.iter().sum::<usize>() + 2 * (cols - 1);
    if total <= TABLE_WIDTH || rows.is_empty() {
        let mut text = vec![];
        for (r, row) in shown.iter().enumerate() {
            let line: Vec<String> =
                row.iter().enumerate().map(|(c, cell)| pad(cell, widths[c], aligns[c])).collect();
            text.push(line.join("  ").trim_end().to_owned());
            if r == 0 {
                text.push(widths.iter().map(|w| "-".repeat(*w)).collect::<Vec<_>>().join("  "));
            }
        }
        return (format!("<pre>{}</pre>", escape(&text.join("\n"))), j);
    }
    let items: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            let mut parts = vec![];
            if let Some(first) = row.first().filter(|cell| !cell.is_empty()) {
                parts.push(format!("<b>{}</b>", inline(first, Ctx::bold())));
            }
            for (c, cell) in row.iter().enumerate().skip(1).filter(|(_, cell)| !cell.is_empty()) {
                let name =
                    header.get(c).filter(|h| !h.is_empty()).cloned().unwrap_or_else(|| format!("#{}", c + 1));
                parts.push(format!("{}: {}", inline(&name, Ctx::bold()), inline(cell, Ctx::default())));
            }
            (!parts.is_empty()).then(|| format!("• {}", parts.join(" · ")))
        })
        .collect();
    (items.join("\n"), j)
}

fn pad(cell: &str, width: usize, align: Align) -> String {
    let gap = width.saturating_sub(cell.chars().count());
    match align {
        Align::Left => format!("{cell}{}", " ".repeat(gap)),
        Align::Right => format!("{}{cell}", " ".repeat(gap)),
        Align::Center => format!("{}{cell}{}", " ".repeat(gap / 2), " ".repeat(gap - gap / 2)),
    }
}
