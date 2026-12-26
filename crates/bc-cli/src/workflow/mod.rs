//! `bcode workflow`: the way of the tasks to their commits, and what sessions and
//! agents say in it.

mod commit;
pub mod report;

pub use commit::approve;

use std::io::{self, IsTerminal};

use anyhow::{Context, Result, bail, ensure};
use bc_client::{Client, call};
use bc_proto::{
    ChecksDecision, Flow, FlowStart, PlanRef, Project, REVIEW_MAX, Reply, Request, Session, SessionChecks,
    SessionKind, Snapshot, Stage,
};

use crate::args::{self, WorkflowCommand};
use crate::input::{origin, required, stdin, value, word};
use crate::output::{print, print_json, print_text};
use crate::projects::{current, snapshot};
use crate::sessions;

pub fn run(args::Workflow { command, project }: args::Workflow) -> Result<()> {
    match command {
        WorkflowCommand::Start { session, task, text, checks } => {
            let start = match (task, text) {
                (Some(task), _) => FlowStart::Task(task),
                (None, Some(text)) => FlowStart::Text(value(text)?.trim().into()),
                (None, None) if checks => FlowStart::Checks,
                (None, None) => FlowStart::Next,
            };
            begin(session, start, project)
        }
        WorkflowCommand::Status { session, json } => status(session, json, project),
        WorkflowCommand::Diff { session, repo } => diff(session, repo, project),
        WorkflowCommand::Check { session, agent } => {
            let how = if agent { ChecksDecision::Agent } else { ChecksDecision::Run };
            decide(session, how, project)
        }
        WorkflowCommand::Skip { session } => decide(session, ChecksDecision::Skip, project),
        WorkflowCommand::Approve(args) => approve(args, project),
        WorkflowCommand::Reject { words } => reject(&words, project),
        WorkflowCommand::Stop { session } => {
            let Chosen { mut client, flow, name, .. } = choose(session, project, Wanted::Any)?;
            if let Some(PlanRef { plan, stage: Some(stage) }) = &flow.plan {
                bail!("{name} is a stage of a plan; stop it with `bcode plan cancel {plan} {stage}`");
            }
            client.request(&Request::StopFlow { flow: flow.id })?;
            print(&format!("{name} has no task any more; its files stay as they are\n"))
        }
    }
}

pub fn ready(summary: &[String], review: Option<String>) -> Result<()> {
    // The summary takes every word after it, so a flag that comes after it is text.
    ensure!(
        !summary.iter().any(|word| word == "--review" || word.starts_with("--review=")),
        "--review goes before the summary: bcode ready --review \"<points>\" \"<what you changed>\""
    );
    let summary = required(summary, "what did you do? Say it in a few lines")?;
    let review =
        review.map(value).transpose()?.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    if let Some(review) = &review {
        let length = review.chars().count();
        ensure!(
            length <= REVIEW_MAX,
            "the review is {length} characters; the most is {REVIEW_MAX}. Keep 3 to 5 short points, a sentence \
             each, and say only what a human has to decide or check"
        );
    }
    let Reply::Ready { missing, .. } = call(&Request::Ready { origin: origin(None)?, summary, review })?
    else {
        bail!("unexpected reply")
    };
    if missing.is_empty() {
        return print(
            "Noted. The checks start when your turn ends, or the user is asked about them: end it now, without \
             doing anything else.\n",
        );
    }
    let commands: Vec<_> =
        missing.iter().map(|repo| format!("  bcode propose --repo {} \"<message>\"\n", word(repo))).collect();
    print(&format!(
        "Noted. Only the commit messages are missing. Propose one for each of these repositories, about what \
         changed and why, in the style of its last commits and without mentioning agents or AI:\n{}\
         Then end your turn, without doing anything else: the checks start, or the user is asked about them.\n",
        commands.concat()
    ))
}

/// What the session does with the checks of its own work.
pub fn checks(command: args::SessionChecks) -> Result<()> {
    let (how, why, said) = match command {
        args::SessionChecks::Run => (SessionChecks::Run, None, "all the checks start when your turn ends"),
        args::SessionChecks::Keep => (SessionChecks::Keep, None, "the checks go on"),
        args::SessionChecks::Skip { why } => {
            let why = required(&why, "say why the checks are not needed: the user sees it")?;
            (SessionChecks::Skip, Some(why), "the work goes to the user's approval when your turn ends")
        }
    };
    call(&Request::SessionChecks { origin: origin(None)?, how, why })?;
    print(&format!("Noted: {said}.\n"))
}

pub fn propose(repo: Option<String>, message: &[String]) -> Result<()> {
    let message = required(message, "the commit message is empty")?;
    call(&Request::Propose { origin: origin(None)?, repo, message })?;
    print(
        "Noted. Don't commit: that happens when the user approves. Propose one for each repository with changes, and end.\n",
    )
}

fn begin(session: Option<String>, start: FlowStart, project: Option<String>) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let session = match session {
        Some(wanted) => sessions::find(&snapshot.sessions, &wanted)?,
        None => {
            let project = current(&mut client, &snapshot, project)?;
            free_session(&snapshot, &project, crate::hook::session().as_deref())?
        }
    };
    let request = Request::StartFlow { session: session.id.clone(), start };
    let Reply::Flow(flow) = client.request(&request)? else { bail!("unexpected reply") };
    print_text(&report::head(&snapshot, &flow))
}

/// `own` is the session that asks, or the only one that there is.
fn free_session<'a>(snapshot: &'a Snapshot, project: &Project, own: Option<&str>) -> Result<&'a Session> {
    let takes = |s: &&Session| s.project == project.id && s.kind == SessionKind::Claude && s.running();
    let mut found: Vec<_> = snapshot.sessions.iter().filter(takes).collect();
    if let Some(own) = found.iter().find(|s| Some(&*s.id) == own) {
        return Ok(own);
    }
    // The others do what their plan says.
    found.retain(|s| s.plan.is_none());
    match found[..] {
        [] => bail!("no session of \"{}\" runs claude; start one with `bcode run`", project.name),
        [session] => Ok(session),
        _ => {
            let names: Vec<_> = found.iter().map(|s| sessions::title(s)).collect();
            bail!("which session? Give one with --session: {}", names.join(", "))
        }
    }
}

fn status(session: Option<String>, json: bool, project: Option<String>) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let flows = match session {
        Some(wanted) => vec![flow_of(&snapshot, &wanted)?],
        None => {
            let project = current(&mut client, &snapshot, project)?;
            snapshot.flows.iter().filter(|f| f.project == project.id).collect()
        }
    };
    if json {
        return print_json(&flows);
    }
    if flows.is_empty() {
        return print("no session has a task\n");
    }
    let reports: Vec<_> = flows.iter().map(|flow| report::whole(&snapshot, flow)).collect();
    print_text(&reports.join("\n"))
}

fn diff(session: Option<String>, repo: Option<String>, project: Option<String>) -> Result<()> {
    let Chosen { mut client, flow, .. } = choose(session, project, Wanted::Changes)?;
    let names: Vec<_> = repo.into_iter().collect();
    let repos = commit::select(&flow, &names)?;
    for repo in &repos {
        let request = Request::Diff { flow: flow.id.clone(), root: repo.root.clone(), path: None };
        let Reply::Text(patch) = client.request(&request)? else { bail!("unexpected reply") };
        if repos.len() > 1 {
            print_text(&format!("# {}", repo.name))?;
        }
        // Exact for a program, which may want to apply it.
        if io::stdout().is_terminal() { print_text(&patch)? } else { print(&patch)? }
    }
    Ok(())
}

fn decide(session: Option<String>, how: ChecksDecision, project: Option<String>) -> Result<()> {
    let wanted = match how {
        ChecksDecision::Run => Wanted::Checks,
        ChecksDecision::Agent => Wanted::Changed,
        ChecksDecision::Skip => Wanted::Stopped,
    };
    let Chosen { mut client, flow, name, .. } = choose(session, project, wanted)?;
    let Flow { id, revision, .. } = flow;
    client.request(&Request::DecideChecks { origin: origin(None)?, flow: id, revision, how })?;
    print(&match how {
        ChecksDecision::Run => format!("checking {name}\n"),
        ChecksDecision::Agent => format!("{name} decides whether the checks run\n"),
        ChecksDecision::Skip => format!("{name} goes on without checks\n"),
    })
}

fn reject(words: &[String], project: Option<String>) -> Result<()> {
    let snapshot = snapshot(&mut Client::connect_or_start()?)?;
    let (session, feedback) = split_feedback(words, |word| match stage_flow(&snapshot, word) {
        Some(_) => Ok(()),
        None => sessions::find(&snapshot.sessions, word).map(drop),
    })?;
    send_back(session, feedback, project)
}

/// Rejects what a session or the stage of a plan did.
pub fn send_back(session: Option<String>, feedback: String, project: Option<String>) -> Result<()> {
    let Chosen { mut client, flow, name, .. } = choose(session, project, Wanted::Approval)?;
    let feedback = if feedback == "-" { stdin()? } else { feedback };
    let Flow { id, revision, .. } = flow;
    client.request(&Request::Reject { flow: id, revision, feedback: feedback.trim().into() })?;
    print(&format!("sent back to {name}\n"))
}

/// The session, if it is there, and what to say to it. A lone word that is not
/// a session is a mistake rather than feedback.
fn split_feedback(words: &[String], find: impl Fn(&str) -> Result<()>) -> Result<(Option<String>, String)> {
    let Some((first, rest)) = words.split_first() else { return Ok((None, String::new())) };
    match find(first) {
        Ok(()) => Ok((Some(first.clone()), rest.join(" "))),
        Err(_) if rest.is_empty() && (first == "-" || first.trim().contains(char::is_whitespace)) => {
            Ok((None, first.clone()))
        }
        Err(e) => Err(e.context("quote the feedback, and give the session before it")),
    }
}

/// The flow that a command is about.
struct Chosen {
    client: Client,
    snapshot: Snapshot,
    flow: Flow,
    /// Of its session, or the stage of a plan.
    name: String,
}

/// What a flow must be waiting for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wanted {
    /// Stopped, or changed after it had finished.
    Stopped,
    /// Changed after it had finished.
    Changed,
    /// The same as stopped, or with a check that could not run.
    Checks,
    Approval,
    Changes,
    Any,
}

impl Wanted {
    fn fits(self, flow: &Flow) -> bool {
        match self {
            Self::Stopped => matches!(flow.stage, Stage::Stopped | Stage::AskChecks),
            Self::Changed => flow.stage == Stage::AskChecks,
            Self::Checks => Self::Stopped.fits(flow) || flow.can_check_again(),
            Self::Approval => flow.stage == Stage::Approval,
            Self::Changes => !flow.repos.is_empty(),
            Self::Any => true,
        }
    }

    /// What to say of a flow that does not fit.
    fn refusal(self) -> &'static str {
        match self {
            Self::Stopped => "is not stopped",
            Self::Changed => "did not change after having finished",
            Self::Checks => "has no checks to run",
            Self::Approval => "does not wait for approval",
            Self::Changes => "has no changes to show yet",
            Self::Any => "has no task",
        }
    }

    /// What to say of the ones that fit.
    fn name(self) -> &'static str {
        match self {
            Self::Stopped => "waits for you to decide about its checks",
            Self::Changed => "changed after having finished",
            Self::Checks => "has checks to run",
            Self::Approval => "waits for approval",
            Self::Changes => "has changes to show",
            Self::Any => "has a task",
        }
    }

    /// The same, of several.
    fn several(self) -> &'static str {
        match self {
            Self::Stopped => "wait for you to decide about their checks",
            Self::Changed => "changed after having finished",
            Self::Checks => "have checks to run",
            Self::Approval => "wait for approval",
            Self::Changes => "have changes to show",
            Self::Any => "have a task",
        }
    }
}

/// The flow of a session or of a stage, or the only one of the project that fits.
fn choose(session: Option<String>, project: Option<String>, wanted: Wanted) -> Result<Chosen> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let flow = match session {
        Some(session) => {
            let flow = flow_of(&snapshot, &session)?;
            let (name, stage) = (report::name(&snapshot, flow), report::stage(flow.stage));
            ensure!(wanted.fits(flow), "{name} {}; it is {stage}", wanted.refusal());
            flow
        }
        None => {
            let project = current(&mut client, &snapshot, project)?;
            only(&snapshot, &project, wanted)?
        }
    };
    let (flow, name) = (flow.clone(), report::name(&snapshot, flow));
    Ok(Chosen { client, snapshot, flow, name })
}

/// The stages of plans are not chosen: `bcode plan` is for them.
fn only<'a>(snapshot: &'a Snapshot, project: &Project, wanted: Wanted) -> Result<&'a Flow> {
    let fits = |flow: &&Flow| flow.project == project.id && wanted.fits(flow);
    let (stages, found): (Vec<_>, Vec<_>) =
        snapshot.flows.iter().filter(fits).partition(|f| f.plan.is_some());
    match found[..] {
        [] if !stages.is_empty() => {
            let names: Vec<_> = stages.iter().map(|flow| &*flow.id).collect();
            bail!("only stages of plans {}; say which one: {}", wanted.several(), names.join(", "))
        }
        [] => bail!("no session of \"{}\" {}; see `bcode workflow status`", project.name, wanted.name()),
        [flow] => Ok(flow),
        _ => {
            let names: Vec<_> = found.iter().map(|flow| report::name(snapshot, flow)).collect();
            bail!("which session? More than one {}: {}", wanted.name(), names.join(", "))
        }
    }
}

/// By session, or by `<plan>/<stage>`.
fn flow_of<'a>(snapshot: &'a Snapshot, session: &str) -> Result<&'a Flow> {
    if let Some(flow) = stage_flow(snapshot, session) {
        return Ok(flow);
    }
    let session = sessions::find(&snapshot.sessions, session)?;
    snapshot.session_flow(&session.id).with_context(|| {
        format!("{} has no task; give it one with `bcode workflow start`", sessions::title(session))
    })
}

fn stage_flow<'a>(snapshot: &'a Snapshot, id: &str) -> Option<&'a Flow> {
    snapshot.flow(id).filter(|flow| flow.plan.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_feedback_from_a_session() {
        let split = |words: &[&str]| {
            let words: Vec<_> = words.iter().map(|w| w.to_string()).collect();
            split_feedback(&words, |word| {
                ensure!(["k3f9", "fix login"].contains(&word), "there is no session \"{word}\"");
                Ok(())
            })
        };
        let session = |name: &str, feedback: &str| (Some(name.to_owned()), feedback.to_owned());
        assert_eq!(split(&[]).unwrap(), (None, "".into()));
        assert_eq!(split(&["k3f9"]).unwrap(), session("k3f9", ""));
        assert_eq!(split(&["fix login", "use", "a", "map"]).unwrap(), session("fix login", "use a map"));
        assert_eq!(split(&["k3f9", "-"]).unwrap(), session("k3f9", "-"));
        assert_eq!(split(&["use a map"]).unwrap(), (None, "use a map".into()));
        assert_eq!(split(&["-"]).unwrap(), (None, "-".into()));
        for wrong in [&["k3f0"][..], &["use", "a", "map"]] {
            let error = format!("{:#}", split(wrong).unwrap_err());
            assert!(error.starts_with("quote the feedback") && error.contains("no session"), "{error}");
        }
    }
}
