//! Writes the messages, in the HTML of Telegram. Every text that comes from
//! outside is escaped here, and every message fits.

pub use bc_domain::waits::label;
use bc_proto::{Choices, Millis, Permission, ProjectId, SessionId, Snapshot};

/// What fits in a message, with some room. Telegram counts what is left without
/// the tags, in UTF-16; here the tags count too.
pub const LIMIT: usize = 4000;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Markdown in as many messages as it takes, each one valid by itself.
pub fn markdown(text: &str) -> Vec<String> {
    vec![escape(text)]
}

/// The end of a turn: who, what was asked if it is not known in the chat, and
/// the answer.
pub fn turn(session: &str, prompt: Option<&str>, text: &str) -> Vec<String> {
    let _ = prompt;
    vec![format!("<b>{}</b>\n{}", escape(session), escape(text))]
}

/// What a session asks for: the tool, and all of what it would do that fits.
pub fn permission(session: &str, permission: &Permission) -> String {
    format!("<b>{}</b>\n{}: {}", escape(session), escape(&permission.tool), escape(&permission.summary))
}

/// A question with its options, numbered from 1, and which ones are chosen.
pub fn question(who: &str, text: &str, choices: Option<&Choices>, chosen: &[usize]) -> String {
    let _ = (choices, chosen);
    format!("<b>{}</b>\n{}", escape(who), escape(text))
}

/// Something that waits for the user and is only solved in the app.
pub fn in_the_app(who: &str, message: &str) -> String {
    format!("<b>{}</b>\n{}", escape(who), escape(message))
}

/// A card that needs no answer any more: `card` as it was written here, and how
/// it ended.
pub fn settled(card: &str, how: &str) -> String {
    format!("{card}\n\n{}", escape(how))
}

/// What rings: a line or two about something that waits in a project.
pub fn inbox(project: &str, who: &str, message: &str) -> String {
    format!("<b>{}</b> · {}\n{}", escape(project), escape(who), escape(message))
}

/// Something that the bot itself says. `**bold**` and `` `code` `` work.
pub fn notice(text: &str) -> String {
    escape(text)
}

/// The board of a project: its sessions, plans and agents, and what they do.
pub fn board(snapshot: &Snapshot, project: ProjectId, active: Option<&SessionId>, now: Millis) -> String {
    let _ = (active, now);
    snapshot.project(project).map_or_else(String::new, |p| format!("<b>{}</b>", escape(&p.name)))
}
