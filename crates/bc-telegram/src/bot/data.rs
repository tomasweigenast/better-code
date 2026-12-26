//! What a button says. Short, versioned by its first letter, and read strictly:
//! anything else is refused, so an old or forged button does nothing.

use bc_proto::{Millis, ProjectId, QuestionId};

/// Telegram takes at most this many bytes.
pub const MAX: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// `permission` is the id of the dialog: it is refused if the session shows another.
    Permission {
        session: String,
        permission: u64,
        allow: bool,
    },
    Option {
        question: QuestionId,
        index: usize,
    },
    Toggle {
        question: QuestionId,
        index: usize,
    },
    SendAnswer {
        question: QuestionId,
    },
    /// Only for the turn that was running when the button was made.
    Stop {
        session: String,
        since: Millis,
    },
    Select {
        project: ProjectId,
        session: String,
    },
    /// A message that was too old to be sent: `send` or discard it.
    Stale {
        id: u32,
        send: bool,
    },
    /// Of a card: `id` is the number of what it shows.
    Shown {
        id: u64,
        verb: Verb,
    },
    /// Of something that the bot asked.
    Ask {
        id: u64,
        choice: Choice,
    },
    /// The screen of a session: in a new message, or in the one of the button.
    Screen {
        session: String,
        again: bool,
    },
}

/// What a card can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Diff,
    Approve,
    Reject,
    RunChecks,
    AgentChecks,
    SkipChecks,
    StartPlan,
    /// The stage that failed, by its place among them.
    Retry(usize),
    StopAgent,
    HandOver,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    Pick(usize),
}

pub fn shown(id: u64, verb: Verb) -> String {
    let verb = match verb {
        Verb::Diff => "diff".to_owned(),
        Verb::Approve => "approve".to_owned(),
        Verb::Reject => "reject".to_owned(),
        Verb::RunChecks => "check".to_owned(),
        Verb::AgentChecks => "agent".to_owned(),
        Verb::SkipChecks => "skip".to_owned(),
        Verb::StartPlan => "start".to_owned(),
        Verb::Retry(index) => format!("retry{index}"),
        Verb::StopAgent => "stop".to_owned(),
        Verb::HandOver => "hand".to_owned(),
    };
    format!("w:{id}:{verb}")
}

fn verb(text: &str) -> Option<Verb> {
    Some(match text {
        "diff" => Verb::Diff,
        "approve" => Verb::Approve,
        "reject" => Verb::Reject,
        "check" => Verb::RunChecks,
        "agent" => Verb::AgentChecks,
        "skip" => Verb::SkipChecks,
        "start" => Verb::StartPlan,
        "stop" => Verb::StopAgent,
        "hand" => Verb::HandOver,
        _ => Verb::Retry(text.strip_prefix("retry")?.parse().ok()?),
    })
}

pub fn ask(id: u64, choice: Choice) -> String {
    match choice {
        Choice::Yes => format!("k:{id}:y"),
        Choice::No => format!("k:{id}:n"),
        Choice::Pick(index) => format!("k:{id}:{index}"),
    }
}

pub fn screen(session: &str, again: bool) -> String {
    format!("v:{session}:{}", yes_no(again))
}

pub fn permission(session: &str, permission: u64, allow: bool) -> String {
    format!("p:{session}:{permission}:{}", yes_no(allow))
}

pub fn option(question: QuestionId, index: usize) -> String {
    format!("q:{question}:{index}")
}

pub fn toggle(question: QuestionId, index: usize) -> String {
    format!("t:{question}:{index}")
}

pub fn send_answer(question: QuestionId) -> String {
    format!("a:{question}")
}

pub fn stop(session: &str, since: Millis) -> String {
    format!("x:{session}:{since}")
}

pub fn select(project: ProjectId, session: &str) -> String {
    format!("s:{project}:{session}")
}

pub fn stale(id: u32, send: bool) -> String {
    format!("c:{id}:{}", yes_no(send))
}

fn yes_no(yes: bool) -> &'static str {
    if yes { "y" } else { "n" }
}

/// `None` for anything that was not made by [`permission`] and the others.
pub fn parse(data: &str) -> Option<Cmd> {
    if data.len() > MAX {
        return None;
    }
    let parts: Vec<&str> = data.split(':').collect();
    let flag = |s: &str| match s {
        "y" => Some(true),
        "n" => Some(false),
        _ => None,
    };
    Some(match parts.as_slice() {
        ["p", session, permission, allow] => Cmd::Permission {
            session: session_id(session)?,
            permission: permission.parse().ok()?,
            allow: flag(allow)?,
        },
        ["q", question, index] => {
            Cmd::Option { question: question.parse().ok()?, index: index.parse().ok()? }
        }
        ["t", question, index] => {
            Cmd::Toggle { question: question.parse().ok()?, index: index.parse().ok()? }
        }
        ["a", question] => Cmd::SendAnswer { question: question.parse().ok()? },
        ["x", session, since] => Cmd::Stop { session: session_id(session)?, since: since.parse().ok()? },
        ["s", project, session] => {
            Cmd::Select { project: project.parse().ok()?, session: session_id(session)? }
        }
        ["c", id, send] => Cmd::Stale { id: id.parse().ok()?, send: flag(send)? },
        ["w", id, what] => Cmd::Shown { id: id.parse().ok()?, verb: verb(what)? },
        ["k", id, choice] => {
            let choice = match flag(choice) {
                Some(true) => Choice::Yes,
                Some(false) => Choice::No,
                None => Choice::Pick(choice.parse().ok()?),
            };
            Cmd::Ask { id: id.parse().ok()?, choice }
        }
        ["v", session, again] => Cmd::Screen { session: session_id(session)?, again: flag(again)? },
        _ => return None,
    })
}

/// Session ids are short and plain; anything else is not one of ours.
fn session_id(text: &str) -> Option<String> {
    let plain = !text.is_empty()
        && text.len() <= 16
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    plain.then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_made_is_read_back() {
        assert_eq!(
            parse(&permission("k3f9", 42, true)),
            Some(Cmd::Permission { session: "k3f9".into(), permission: 42, allow: true })
        );
        assert_eq!(parse(&option(7, 2)), Some(Cmd::Option { question: 7, index: 2 }));
        assert_eq!(parse(&toggle(7, 0)), Some(Cmd::Toggle { question: 7, index: 0 }));
        assert_eq!(parse(&send_answer(7)), Some(Cmd::SendAnswer { question: 7 }));
        assert_eq!(parse(&stop("k3f9", 123)), Some(Cmd::Stop { session: "k3f9".into(), since: 123 }));
        assert_eq!(parse(&select(3, "k3f9")), Some(Cmd::Select { project: 3, session: "k3f9".into() }));
        assert_eq!(parse(&stale(9, false)), Some(Cmd::Stale { id: 9, send: false }));
        for verb in
            [Verb::Diff, Verb::Approve, Verb::Reject, Verb::RunChecks, Verb::AgentChecks, Verb::SkipChecks]
                .into_iter()
                .chain([Verb::StartPlan, Verb::Retry(3), Verb::StopAgent, Verb::HandOver])
        {
            assert_eq!(parse(&shown(u64::MAX, verb)), Some(Cmd::Shown { id: u64::MAX, verb }));
        }
        for choice in [Choice::Yes, Choice::No, Choice::Pick(2)] {
            assert_eq!(parse(&ask(8, choice)), Some(Cmd::Ask { id: 8, choice }));
        }
        assert_eq!(parse(&screen("k3f9", true)), Some(Cmd::Screen { session: "k3f9".into(), again: true }));
    }

    #[test]
    fn anything_else_is_refused() {
        for data in [
            "",
            "p",
            "p:k3f9:1:maybe",
            "q:x:0",
            "q:1",
            "s:1:",
            "x:a b:1",
            "zz:1:2",
            "c:1:y:extra",
            "w:1:nope",
            "w:1:retry",
            "k:1:x",
            "v:a b:y",
        ] {
            assert_eq!(parse(data), None, "{data}");
        }
        assert_eq!(parse(&format!("q:1:{}", "9".repeat(70))), None);
    }
}
