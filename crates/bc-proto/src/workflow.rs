//! The way of a change from its task to its commits: the queue of tasks, the
//! checks, the approval of the user, and how each project wants all that.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{AgentChoice, AgentId, Millis, Note, PlanRef, ProjectId, SessionId};

/// Shown as `t12`.
pub type TaskId = i64;
/// The id of its session, or `<plan>/<stage>`.
pub type FlowId = String;

/// Some work that waits for a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: TaskId,
    pub project: ProjectId,
    /// The only one that takes it. None for the first one that is free.
    pub session: Option<SessionId>,
    pub text: String,
    pub created_at: Millis,
}

/// The most characters that a review may have: three to five short points.
pub const REVIEW_MAX: usize = 600;

/// Some work since it starts until its changes are committed. A session does
/// it, or an agent if it is a stage of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub id: FlowId,
    pub session: Option<SessionId>,
    /// The agent that does it, or the last one that did.
    #[serde(default)]
    pub agent: Option<AgentId>,
    #[serde(default)]
    pub plan: Option<PlanRef>,
    pub project: ProjectId,
    /// None for changes that were already there.
    pub task: Option<String>,
    pub stage: Stage,
    /// Grows with every stage. A decision names the one that it is about, so
    /// that it never decides about something else.
    pub revision: u64,
    /// When `stage` began.
    pub since: Millis,
    /// What the session said that it did.
    pub summary: Option<String>,
    /// What a human has to look at to review it: at most [`REVIEW_MAX`]
    /// characters, from the last `bcode ready` that had it. Missing in the
    /// data of older versions.
    #[serde(default)]
    pub review: Option<String>,
    /// Times that the checks sent it back to the session.
    pub round: u32,
    pub max_rounds: u32,
    /// The ones of the last round, in the order in which they run.
    pub checks: Vec<Check>,
    /// The risks that whoever does it says are not real. No check repeated them
    /// since.
    #[serde(default)]
    pub dismissed: Vec<Dismissed>,
    /// Why the user has to decide, if it is not just the usual approval.
    pub reason: Option<String>,
    /// What would be committed. Only since [`Stage::Approval`].
    pub repos: Vec<RepoChanges>,
}

impl Flow {
    /// Whether it is stopped until the user does something.
    pub fn needs_user(&self) -> bool {
        matches!(self.stage, Stage::Stopped | Stage::AskChecks | Stage::Approval)
    }

    /// Whether it waits for the approval because a check could not run, so that
    /// the user can run it again. Not once a part of it is committed: the
    /// checks would see only the rest.
    pub fn can_check_again(&self) -> bool {
        self.stage == Stage::Approval
            && self.checks.iter().any(|check| check.state == CheckState::Error)
            && self.repos.iter().all(|repo| repo.commit.is_none())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// The session does the task.
    #[default]
    Working,
    /// The session corrects what the checks or the user found.
    Fixing,
    /// The user went on talking to the session after it had finished.
    Continuing,
    /// The session ended its turn, or its process, without saying that it
    /// finished. The user runs the checks, skips them, or talks to it.
    Stopped,
    /// It had finished, and changed after the user wrote to it. The user runs
    /// the checks, skips them, or leaves it to the session.
    AskChecks,
    /// The session may be answering the user meanwhile.
    Checking,
    /// An agent writes the commit messages.
    Drafting,
    /// The user approves or rejects.
    Approval,
    Committing,
    /// `/clear` was sent.
    Clearing,
}

/// What the user says about the checks of some work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksDecision {
    Run,
    /// The session says whether they are needed. Only in [`Stage::AskChecks`].
    Agent,
    Skip,
}

/// What a session does with its checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionChecks {
    /// All of them, from the start, when its turn ends.
    Run,
    /// The ones that run go on, whatever it changed until now.
    Keep,
    Skip,
}

/// A risk that whoever does the work says is not real. It is only their word:
/// the user did not accept it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dismissed {
    /// The id of the risk (`R1a2b3c`), not of its note.
    pub id: String,
    /// As the check wrote it, with its file.
    pub title: String,
    pub reason: String,
}

/// A step of the checks, and what came out of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    /// The ones of a group run at the same time.
    pub group: usize,
    pub agent: Option<AgentId>,
    pub state: CheckState,
    /// Its verdict in a line, or why there is none.
    pub summary: Option<String>,
    /// The notes that it left, without the verdict.
    pub findings: Vec<Note>,
    /// The changed files that it did not open, or not whole. Only of a review.
    #[serde(default)]
    pub unread: Vec<String>,
    /// What it was not allowed to do.
    #[serde(default)]
    pub denied: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    #[default]
    Pending,
    Running,
    Passed,
    /// It found something that has to be corrected.
    Failed,
    /// It could not check.
    Error,
}

/// The changes in a repository of the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoChanges {
    pub root: PathBuf,
    /// What to call it. Unique among the repositories of the project.
    pub name: String,
    /// None if no branch is checked out.
    pub branch: Option<String>,
    /// The proposed one.
    pub message: String,
    /// The ones from before the task go first.
    pub files: Vec<ChangedFile>,
    /// How many more there are.
    pub more_files: usize,
    /// First lines of the commits that somebody made during the task.
    pub made: Vec<String>,
    /// What the guard found, also in the proposed message.
    pub traces: Vec<Trace>,
    /// The commit, once it exists.
    pub commit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    /// Relative to the repository.
    pub path: String,
    pub change: FileChange,
    /// Lines. None if it is not text.
    pub lines: Option<LineCount>,
    pub before: Before,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineCount {
    pub added: usize,
    pub removed: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
}

/// Whether a file had uncommitted changes when the task started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Before {
    #[default]
    No,
    /// And it changed again during the task.
    Partly,
    /// It is as it was: not part of the task. Left out unless the user wants it.
    Yes,
}

/// Something that tells that better-code or an AI was there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    pub place: TracePlace,
    /// The text that gives it away.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TracePlace {
    Message,
    Branch,
    /// In the name or in the added lines of a file.
    File(String),
}

/// A part of the changes of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPart {
    /// As it is called among the changes of the project.
    pub file: String,
    pub text: String,
    /// The first one is 1.
    pub part: usize,
    pub parts: usize,
}

/// What to commit in a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoCommit {
    pub root: PathBuf,
    pub message: String,
    /// The changed files that stay uncommitted.
    #[serde(default)]
    pub leave_out: Vec<String>,
}

/// What a flow starts with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowStart {
    /// The first task of the queue that the session can take.
    Next,
    Task(TaskId),
    Text(String),
    /// The checks, for what already changed.
    Checks,
}

/// What each project decides about the work in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    /// Groups run one after the other; the steps of a group, at the same time.
    pub checks: Vec<Vec<Step>>,
    /// Times that the checks can send the work back to the session.
    pub max_rounds: u32,
    /// Goes on without asking when nothing was found.
    pub auto_approve: bool,
    /// After the approval, in this order.
    pub commit: bool,
    pub clear: bool,
    pub next: bool,
    /// Who proposes the messages of the commits.
    pub messages: MessagesBy,
    /// The agent of [`MessagesBy::Agent`].
    pub writer: AgentChoice,
    /// Refuses commits that tell that better-code or an AI was there.
    pub guard: bool,
    /// Files with more lines are not read whole. None for no limit.
    pub read_guard: Option<usize>,
    /// Compacts the session while the checks run, if it uses more than this
    /// percentage of its context. None for never.
    pub compact_above: Option<u8>,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            checks: vec![vec![Step::new(StepKind::Review)], vec![Step::new(StepKind::Tests)]],
            max_rounds: 2,
            auto_approve: false,
            commit: true,
            clear: true,
            next: true,
            messages: MessagesBy::Agent,
            writer: AgentChoice::default(),
            guard: true,
            read_guard: Some(350),
            compact_above: Some(50),
        }
    }
}

/// Who proposes the messages of the commits. The user has the last word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessagesBy {
    /// One that only does that, once the checks are over.
    #[default]
    Agent,
    /// The session that did the work, when it says that it finished.
    Session,
    /// Nobody: the user writes them.
    User,
}

/// An agent that checks what a session did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Unique in the project.
    pub name: String,
    pub kind: StepKind,
    /// What it does. Only for [`StepKind::Custom`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// Whether it can change files. Only for [`StepKind::Custom`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edits: bool,
    #[serde(default)]
    pub choice: AgentChoice,
}

impl Step {
    pub fn new(kind: StepKind) -> Self {
        let name = match kind {
            StepKind::Review => "review",
            StepKind::Tests => "tests",
            StepKind::Custom => "",
        };
        Self { name: name.into(), kind, prompt: String::new(), edits: false, choice: AgentChoice::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Review,
    /// Writes and runs tests.
    Tests,
    Custom,
}

#[cfg(test)]
mod tests {
    use serde_json::{from_str, json, to_value};

    use super::*;

    #[test]
    fn what_a_config_does_not_say_is_the_default() {
        assert_eq!(from_str::<ProjectConfig>("{}").unwrap(), ProjectConfig::default());
        let config: ProjectConfig = from_str(
            r#"{"checks": [[{"name": "lint", "kind": "custom", "prompt": "run it"}]], "max_rounds": 1,
                "read_guard": null}"#,
        )
        .unwrap();
        let step = &config.checks[0][0];
        assert_eq!(
            (step.prompt.as_str(), step.edits, &step.choice),
            ("run it", false, &AgentChoice::default())
        );
        assert_eq!((config.max_rounds, config.read_guard, config.commit), (1, None, true));
        assert_eq!((config.messages, &config.writer), (MessagesBy::Agent, &AgentChoice::default()));
        assert_eq!(from_str::<ProjectConfig>(&to_value(&config).unwrap().to_string()).unwrap(), config);
        // A typo is not the same as nothing.
        for bad in [r#"{"nope": 1}"#, r#"{"checks": [[{"name": "x", "kind": "lint"}]]}"#] {
            assert!(from_str::<ProjectConfig>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn traces_say_where_they_are() {
        let trace = |place| to_value(Trace { place, text: "x".into() }).unwrap();
        assert_eq!(trace(TracePlace::Message), json!({"place": "message", "text": "x"}));
        assert_eq!(trace(TracePlace::File("a.rs".into())), json!({"place": {"file": "a.rs"}, "text": "x"}));
    }
}
