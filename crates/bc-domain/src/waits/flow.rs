//! How the work on a task is said.

use bc_proto::{Check, CheckState, Flow, LineCount, NoteKind, RepoChanges, Session, Stage};

use super::{State, first_line, plain, state};

/// What a stage is called where there is room for a word or two.
pub fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "On its task",
        Stage::Fixing => "Fixing",
        Stage::Continuing => "Continuing",
        Stage::Stopped => "Not finished?",
        Stage::AskChecks => "Run checks?",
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
        Stage::AskChecks if flow.reason.is_some() => {
            "The agent did not say whether the checks have to run: it is up to you".into()
        }
        Stage::AskChecks => "Its changes wait for you to say whether the checks run".into(),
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

/// How many times the checks sent it back, if they did.
pub fn round(flow: &Flow) -> Option<String> {
    (flow.round > 0).then(|| match flow.max_rounds {
        0 => format!("Round {}", flow.round),
        max => format!("Round {} of {max}", flow.round),
    })
}

/// How the checks went, all of them together.
pub fn checks_result(checks: &[Check]) -> String {
    let count = |state| checks.iter().filter(|c| c.state == state).count();
    let all = checks.len();
    match (count(CheckState::Passed), count(CheckState::Failed), count(CheckState::Error)) {
        _ if all == 0 => "Not checked".into(),
        (passed, ..) if passed == all => match all {
            1 => format!("{} passed", checks[0].name),
            _ => "All checks passed".into(),
        },
        (_, 0, 0) => "Not all checks ran".into(),
        (_, 0, errors) => format!("{errors} of {all} checks could not run"),
        (_, failed, _) => format!("{failed} of {all} checks found problems"),
    }
}

pub fn risks(flow: &Flow) -> usize {
    let findings = flow.checks.iter().flat_map(|c| &c.findings);
    findings.filter(|note| note.kind == NoteKind::Risk).count()
}

/// What there is to approve, e.g. "3 files in api and web".
pub fn changes(repos: &[RepoChanges]) -> String {
    let changed = |repo: &&RepoChanges| !repo.files.is_empty() || repo.more_files > 0;
    let repos: Vec<_> = repos.iter().filter(changed).collect();
    let files: usize = repos.iter().map(|r| r.files.len() + r.more_files).sum();
    let place = match repos.as_slice() {
        [] => return "No changes".into(),
        [one] => one.name.clone(),
        [one, other] => format!("{} and {}", one.name, other.name),
        all => format!("{} repositories", all.len()),
    };
    format!("{} in {place}", count(files, "file"))
}

/// How many lines were added and removed, without the zeros.
pub fn lines(lines: LineCount) -> (Option<String>, Option<String>) {
    let shown = |sign: &str, n: usize| (n > 0).then(|| format!("{sign}{n}"));
    (shown("+", lines.added), shown("−", lines.removed))
}
