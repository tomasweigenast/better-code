//! The few commands of Claude Code that can be sent, and how they end: no
//! turn ends with them, so the state of the session says it.

use bc_domain::remote::{self, Line};
use bc_domain::waits::{self, State};
use bc_proto::{Millis, SessionId, Snapshot};

use super::{Bot, Pending, ScreenTo};
use crate::{Action, Command, Effect, Sender};

/// How long Claude Code can take to begin with a command.
const TAKES: Millis = 20_000;
/// How long a conversation can take to be compacted before the screen is shown.
const COMPACTS: Millis = 10 * 60_000;

/// A command that was sent, until it ends.
#[derive(Clone, Debug)]
pub(super) struct Doing {
    /// Who sent it: it is checked again for what comes after.
    pub from: Sender,
    pub command: Command,
    pub conversation: Option<String>,
    /// The session was seen while it compacted.
    pub began: bool,
    pub at: Millis,
    pub thread: Option<i64>,
}

/// These open something in the terminal that has to be answered there.
const MENUS: &[&str] = &[
    "add-dir",
    "agents",
    "bashes",
    "chrome",
    "config",
    "context",
    "copy",
    "cost",
    "diff",
    "doctor",
    "effort",
    "export",
    "fast",
    "help",
    "hooks",
    "ide",
    "keybindings",
    "login",
    "mcp",
    "memory",
    "model",
    "permissions",
    "plugin",
    "plugins",
    "resume",
    "rewind",
    "settings",
    "skills",
    "stats",
    "status",
    "tasks",
    "theme",
    "usage",
];
const ENDS: &[&str] = &["exit", "quit", "logout"];

/// What a text is, if it is not for Claude: a command, or why it can't be sent.
pub(super) fn read(text: &str) -> Option<Result<Command, String>> {
    let (name, rest) = match remote::read(text) {
        Line::Empty | Line::Text => return None,
        Line::Shell => {
            let why =
                "What starts with `!` runs in the terminal of the computer: that can't be done from here.";
            return Some(Err(why.to_owned()));
        }
        Line::Slash { name, rest } => (name, rest),
    };
    Some(match name {
        "compact" => Ok(Command::Compact { instructions: rest.to_owned() }),
        "clear" if rest.is_empty() => Ok(Command::Clear),
        "clear" => Err("Send `/clear` with nothing after it.".to_owned()),
        _ if MENUS.contains(&name) => Err(format!(
            "`/{name}` opens a menu in the terminal, which can't be answered from here. Only `/compact` and \
             `/clear` can be sent."
        )),
        _ if ENDS.contains(&name) => Err(format!(
            "`/{name}` ends the session, and it can't be started again from here. Only `/compact` and `/clear` \
             can be sent."
        )),
        _ => Err("Of the commands, only `/compact` and `/clear` can be sent from here.".to_owned()),
    })
}

/// What there is to follow of an action, once the core takes it.
pub(super) fn following(
    from: &Sender,
    action: &Action,
    thread: Option<i64>,
    now: Millis,
) -> Option<(SessionId, Doing)> {
    let Action::Command { session, conversation, command } = action else { return None };
    let (from, command, conversation) = (from.clone(), command.clone(), conversation.clone());
    Some((session.clone(), Doing { from, command, conversation, began: false, at: now, thread }))
}

impl Bot {
    /// Says how each command ended, with the screen of its session.
    pub(super) fn commands(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        let mut ended: Vec<(SessionId, &str)> = vec![];
        for (id, doing) in &mut self.doing {
            let Some(session) = snap.session(id).filter(|session| session.running()) else {
                ended.push((id.clone(), ""));
                continue;
            };
            let late = now - doing.at;
            match doing.command {
                Command::Compact { .. } => {
                    let compacting = waits::state(session) == State::Compacting;
                    doing.began |= compacting;
                    if doing.began && !compacting {
                        ended.push((id.clone(), "`/compact` ended."));
                    } else if doing.began && late > COMPACTS {
                        ended.push((id.clone(), "`/compact` is still running."));
                    } else if !doing.began && late > TAKES {
                        ended.push((id.clone(), "Claude Code did not say that it took `/compact`."));
                    }
                }
                Command::Clear => {
                    if session.claude_id != doing.conversation {
                        ended.push((id.clone(), "The conversation is cleared: a new one began."));
                    } else if late > TAKES {
                        ended.push((id.clone(), "Claude Code did not say that it took `/clear`."));
                    }
                }
            }
        }
        for (session, said) in ended {
            let Some(doing) = self.doing.remove(&session).filter(|_| !said.is_empty()) else { continue };
            let screen = ScreenTo { session: session.clone(), edit: None, said: Some(said.to_owned()) };
            let pending = Pending { thread: doing.thread, screen: Some(screen), ..Pending::default() };
            self.emit_act(&doing.from, Action::ReadScreen { session }, pending, now, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_commands_are_taken_also_after_what_is_not_seen() {
        for before in ["", "  ", "\u{200B}", "\u{FEFF}\n"] {
            assert_eq!(read(&format!("{before}/clear")), Some(Ok(Command::Clear)));
            let compact = Command::Compact { instructions: "the plan".into() };
            assert_eq!(read(&format!("{before}/compact  the plan")), Some(Ok(compact)));
            for text in ["/model", "/exit", "/deploy now", "/clear all", "!ls", "/", "/Clear", "/compact2"] {
                assert!(matches!(read(&format!("{before}{text}")), Some(Err(_))), "{before:?}{text}");
            }
        }
        assert_eq!(read("look at /clear"), None);
    }
}
