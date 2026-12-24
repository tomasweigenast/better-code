//! Writes the messages, in the HTML of Telegram. Every text that comes from
//! outside is escaped here, and every message fits.

mod board;
mod cards;
mod inline;
mod markdown;
mod text;
mod work;

#[cfg(test)]
mod check;
#[cfg(test)]
mod tests;

pub use bc_domain::waits::label;
use bc_proto::{
    Agent, Choices, Flow, Millis, Permission, Plan, ProjectId, RepoChanges, RepoCommit, SessionId, Snapshot,
};

/// What fits in a message, with some room. Telegram counts the text without
/// the tags, in UTF-16 units and up to 4096; the HTML is counted here, tags
/// included, which is never less.
pub const LIMIT: usize = 4000;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Markdown in as many messages as it takes, each one valid by itself. Blank
/// text gives none.
pub fn markdown(text: &str) -> Vec<String> {
    markdown::markdown(text)
}

/// The end of a turn: who, what was asked if it is not known in the chat, and
/// the answer. It is always at least one message.
pub fn turn(session: &str, prompt: Option<&str>, text: &str) -> Vec<String> {
    cards::turn(session, prompt, text)
}

/// What a session asks for: the tool, and all of what it would do that fits.
pub fn permission(session: &str, permission: &Permission) -> String {
    cards::permission(session, permission)
}

/// A question with its options, numbered from 1, and which ones are chosen.
pub fn question(who: &str, text: &str, choices: Option<&Choices>, chosen: &[usize]) -> String {
    cards::question(who, text, choices, chosen)
}

/// Something that waits for the user and is only solved in the app.
pub fn in_the_app(who: &str, message: &str) -> String {
    cards::in_the_app(who, message)
}

/// A card that needs no answer any more: `card` as it was written here, and how
/// it ended.
pub fn settled(card: &str, how: &str) -> String {
    cards::settled(card, how)
}

/// What rings: a line or two about something that waits in a project.
pub fn inbox(project: &str, who: &str, message: &str) -> String {
    cards::inbox(project, who, message)
}

/// Something that the bot itself says. `**bold**` and `` `code` `` work.
pub fn notice(text: &str) -> String {
    cards::notice(text)
}

/// The board of a project: its sessions, plans and agents, and what they do.
pub fn board(snapshot: &Snapshot, project: ProjectId, active: Option<&SessionId>, now: Millis) -> String {
    board::board(snapshot, project, active, now)
}

/// Work that waits for an approval: its summary, checks and files.
pub fn approval(title: &str, flow: &Flow) -> String {
    work::approval(title, flow)
}

/// Work whose session stopped without finishing, and what it said last.
pub fn stopped(title: &str, flow: &Flow, said: Option<&str>) -> String {
    work::stopped(title, flow, said)
}

/// A plan that waits: its stages if it is a draft, or what failed.
pub fn plan(plan: &Plan) -> String {
    work::plan(plan)
}

/// An agent that stalled: why, and its last activity.
pub fn agent(title: &str, agent: &Agent) -> String {
    work::agent(title, agent)
}

/// What would be committed in a repository, before it is approved.
pub fn commit(repo: &RepoChanges, commit: &RepoCommit) -> String {
    work::commit(repo, commit)
}

/// Whether [`commit`] shows all of a message.
pub fn shows_whole(message: &str) -> bool {
    work::shows_whole(message)
}

/// The confirmation of an approval that commits nothing.
pub fn approve(title: &str, commits: bool) -> String {
    work::approve(title, commits)
}

/// The beginning of the patch of each repository.
pub fn diff(title: &str, patches: &[(String, String)]) -> String {
    work::diff(title, patches)
}

/// The bottom of the terminal of a session, as text.
pub fn screen(said: Option<&str>, who: &str, text: &str) -> String {
    work::screen(said, who, text)
}
