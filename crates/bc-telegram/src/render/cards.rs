//! The cards of the bot: what a session asks, how a turn ended, what waits.

use bc_proto::{Choices, Permission};

use super::LIMIT;
use super::inline::marks;
use super::markdown::{markdown, render_all};
use super::text::{clip, literal, one_line, prose, truncate, units};

/// The most options that a question shows; the rest are counted.
const MAX_OPTIONS: usize = 40;
/// What the options of a question may take, at most, for the room they need.
const OPTIONS_CHARS: usize = 1_800;

/// The end of a turn: who, what was asked if it is not known in the chat, and
/// the answer. The header goes on the first message only.
pub(super) fn turn(session: &str, prompt: Option<&str>, text: &str) -> Vec<String> {
    let mut head = format!("<b>{}</b>", literal(&clip(&one_line(session), 100)));
    if let Some(prompt) = prompt.map(one_line).filter(|p| !p.is_empty()) {
        head.push_str(&format!("\n<blockquote>“{}”</blockquote>", prose(&clip(&prompt, 200))));
    }
    let mut body = markdown(text);
    if body.is_empty() {
        body.push("<i>The turn ended without text.</i>".to_owned());
    }
    if units(&head) + 1 + units(&body[0]) <= LIMIT {
        body[0] = format!("{head}\n{}", body[0]);
    } else {
        body.insert(0, head);
    }
    body
}

/// What a session asks for. The tool and what it would run are shown in
/// full, or the message says at the top how much is missing.
pub(super) fn permission(session: &str, permission: &Permission) -> String {
    let head = format!(
        "<b>{}</b>\nWants to use <b>{}</b>",
        literal(&clip(&one_line(session), 100)),
        literal(&clip(&one_line(&permission.tool), 80)),
    );
    let summary = permission.summary.trim_end();
    let total = summary.chars().count();
    // bc shortens long summaries itself, and marks it with an ellipsis.
    let shortened = summary.ends_with('…');
    let build = |shown: usize| {
        let mut parts = vec![];
        if shown < total {
            parts.push(format!(
                "<b>⚠ Cut:</b> only the first {shown} of {total} characters are shown, \
                 {} are missing. Read the rest in the app before you decide.",
                total - shown
            ));
        }
        if shortened {
            parts.push("<b>⚠ Shortened before it got here:</b> the text ends in “…”.".to_owned());
        }
        parts.push(head.clone());
        if total == 0 {
            parts.push("<i>There are no details.</i>".to_owned());
        } else {
            let kept: String = summary.chars().take(shown).collect();
            parts.push(format!("<pre>{}</pre>", literal(&kept)));
        }
        parts.join("\n")
    };
    let full = build(total);
    if units(&full) <= LIMIT {
        return full;
    }
    // The most that fits, found by halving the range.
    let (mut lo, mut hi) = (0, total);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if units(&build(mid)) <= LIMIT {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    truncate(&build(lo), LIMIT)
}

/// A question: its text, then the options numbered from 1. `chosen` are the
/// options picked by the user, by position.
pub(super) fn question(who: &str, text: &str, choices: Option<&Choices>, chosen: &[usize]) -> String {
    let head = format!("<b>{}</b>", literal(&clip(&one_line(who), 100)));
    let options = choices.map_or_else(String::new, |choices| options_html(choices, chosen));
    let separators = usize::from(!options.is_empty()) + 1;
    let budget = LIMIT.saturating_sub(units(&head) + units(&options) + separators);
    let body = fit_text(text, budget);
    let mut parts = vec![head];
    if !body.is_empty() {
        parts.push(body);
    }
    if !options.is_empty() {
        parts.push(options);
    }
    truncate(&parts.join("\n"), LIMIT)
}

fn options_html(choices: &Choices, chosen: &[usize]) -> String {
    let count = choices.options.len();
    let shown = count.min(MAX_OPTIONS);
    let per = (OPTIONS_CHARS / count.max(1)).clamp(20, 300);
    let mut lines: Vec<String> = choices
        .options
        .iter()
        .enumerate()
        .take(shown)
        .map(|(i, option)| {
            let picked = chosen.contains(&i);
            // Only where several can be chosen: elsewhere pressing one answers.
            let mark = match (choices.many, picked) {
                (true, true) => "☑ ",
                (true, false) => "☐ ",
                (false, _) => "",
            };
            let recommended = if i == choices.recommended { " <i>(recommended)</i>" } else { "" };
            format!("{}. {mark}{}{recommended}", i + 1, prose(&clip(&one_line(option), per)))
        })
        .collect();
    if count > shown {
        lines.push(format!("<i>and {} more</i>", count - shown));
    }
    lines.join("\n")
}

/// The question's Markdown, as much as fits in `budget`. A cut is marked.
fn fit_text(text: &str, budget: usize) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let full = render_all(text);
    if units(&full) <= budget {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| format!("{}…", chars[..n].iter().collect::<String>());
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if units(&render_all(&cut(mid))) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        return String::new();
    }
    render_all(&cut(lo))
}

/// Something that waits for the user and is solved in the app only.
pub(super) fn in_the_app(who: &str, message: &str) -> String {
    format!(
        "<b>{}</b>\n{}\nSolve it in the app.",
        literal(&clip(&one_line(who), 100)),
        marks(&clip(message.trim(), 600), true),
    )
}

/// A card that needs no answer any more, and how it ended. Whatever the card
/// is, the result fits and is valid.
pub(super) fn settled(card: &str, how: &str) -> String {
    let how = prose(&clip(&one_line(how), 300));
    if how.is_empty() {
        return truncate(card, LIMIT);
    }
    let how = format!("<i>{how}</i>");
    if card.is_empty() {
        return how;
    }
    // The outcome always stays: the card gives way to it.
    let budget = LIMIT.saturating_sub(units(&how) + 2);
    format!("{}\n\n{how}", truncate(card, budget))
}

/// What rings: the project, who waits, and a short excerpt without marks.
pub(super) fn inbox(project: &str, who: &str, message: &str) -> String {
    let mut head = format!("<b>{}</b>", literal(&clip(&one_line(project), 80)));
    let who = one_line(who);
    if !who.is_empty() {
        head.push_str(&format!(" · {}", literal(&clip(&who, 80))));
    }
    let mut lines = vec![head];
    lines.extend(excerpt(message).iter().map(|line| prose(line)));
    lines.join("\n")
}

/// The first two lines of `message`, without Markdown marks.
fn excerpt(message: &str) -> Vec<String> {
    message
        .lines()
        .map(|line| plain_line(line.trim()))
        .filter(|line| !line.is_empty())
        .take(2)
        .map(|line| clip(&line, 160))
        .collect()
}

fn plain_line(line: &str) -> String {
    let t = line.trim_start_matches(['#', '>', ' ']);
    let t = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).unwrap_or(t);
    let t = t.replace("**", "").replace("~~", "").replace('`', "");
    // A link shows its label.
    let mut out = String::new();
    let mut rest = t.as_str();
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|c| open + c) else { break };
        let Some(end) = rest[close..].find(')').map(|e| close + e) else { break };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    one_line(&out)
}

/// Something the bot itself says. Only **bold** and `code` are parsed.
pub(super) fn notice(text: &str) -> String {
    truncate(&marks(text, true), LIMIT)
}
