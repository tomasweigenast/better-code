//! How the work on a task is said.

use bc_proto::{CheckState, Flow, Session, Stage};

use super::{State, first_line, plain, state};

/// What a stage is called where there is room for a word or two.
pub fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "On its task",
        Stage::Fixing => "Fixing",
        Stage::Continuing => "Continuing",
        Stage::Stopped => "Not finished?",
        Stage::Checking => "Checking",
        Stage::Drafting => "Writing the message",
        Stage::Approval => "To approve",
        Stage::Committing => "Committing",
        Stage::Clearing => "Clearing",
    }
}

/// The same in a sentence.
pub fn stage_sentence(flow: &Flow) -> String {
    match flow.stage {
        Stage::Working => "Works on the task".into(),
        Stage::Fixing if flow.round > 0 => "Fixes what the checks found".into(),
        Stage::Fixing => "Fixes what you asked for".into(),
        Stage::Continuing => "Goes on after it had finished, because you wrote to it".into(),
        Stage::Stopped => "Ended its turn without saying that it finished".into(),
        Stage::Checking => match running_checks(flow) {
            names if names.is_empty() => "Waits for the checks".into(),
            names => format!("Being checked: {names}"),
        },
        Stage::Drafting => "An agent writes the commit message".into(),
        Stage::Approval => "Its changes wait for your approval".into(),
        Stage::Committing => "Commits the changes".into(),
        Stage::Clearing => "Clears its conversation".into(),
    }
}

fn running_checks(flow: &Flow) -> String {
    let running = flow.checks.iter().filter(|c| c.state == CheckState::Running);
    running.map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// Whether the stage says more about a session than what the session does.
pub fn leads(stage: Stage) -> bool {
    !matches!(stage, Stage::Working | Stage::Fixing | Stage::Continuing)
}

/// The stage to show instead of the state of a session. What the session
/// can't do without the user goes first.
pub fn shown_stage(session: &Session, flow: Option<&Flow>) -> Option<Stage> {
    let stage = flow.map(|flow| flow.stage).filter(|stage| leads(*stage))?;
    (session.running() && state(session) != State::Permission).then_some(stage)
}

/// What a flow is about, in a line.
pub fn title(flow: &Flow) -> String {
    match flow.task.as_deref().map(plain).filter(|task| !task.is_empty()) {
        Some(task) => first_line(&task).to_owned(),
        None => "Changes that were already there".into(),
    }
}

pub fn count(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}
