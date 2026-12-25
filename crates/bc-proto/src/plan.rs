//! Plans: some work split in stages that run by themselves, each one on a
//! branch of its own, and end up together in every repository or in none.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{AgentChoice, AgentId, Check, FlowId, Millis, ProjectId, SessionId, Step};

/// The name of the plan, with a number if another one had it.
pub type PlanId = String;
/// Unique in its plan.
pub type StageId = String;

/// What some work of a plan is for.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlanRef {
    pub plan: PlanId,
    /// None for the end of the plan, when its stages are put together.
    pub stage: Option<StageId>,
}

impl PlanRef {
    pub fn stage(plan: &str, stage: &str) -> Self {
        Self { plan: plan.into(), stage: Some(stage.into()) }
    }

    /// The flow of the stage. No session has such an id.
    pub fn flow(&self) -> FlowId {
        format!("{}/{}", self.plan, self.stage.as_deref().unwrap_or_default())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: PlanId,
    pub project: ProjectId,
    pub spec: PlanSpec,
    pub status: PlanStatus,
    /// The ones of `spec`, in the same order.
    pub stages: Vec<PlanStage>,
    /// The repositories that the plan can change.
    pub repos: Vec<PlanRepo>,
    /// What happens once every stage is done, in order.
    pub finish: Vec<FinishStep>,
    pub created_at: Millis,
    pub started_at: Option<Millis>,
    pub ended_at: Option<Millis>,
}

impl Plan {
    pub fn stage(&self, id: &str) -> Option<&PlanStage> {
        self.stages.iter().find(|stage| stage.id == id)
    }

    pub fn stage_mut(&mut self, id: &str) -> Option<&mut PlanStage> {
        self.stages.iter_mut().find(|stage| stage.id == id)
    }

    /// The step that failed: the plan waits for the user to try it again.
    pub fn failed_step(&self) -> Option<&FinishStep> {
        self.finish.iter().find(|step| step.state == StepState::Failed)
    }

    /// What to call it in a list.
    pub fn label(&self) -> &str {
        if self.spec.title.is_empty() { &self.id } else { &self.spec.title }
    }

    /// Whether something of it runs, or is about to.
    pub fn active(&self) -> bool {
        match self.status {
            PlanStatus::Running => self.stages.iter().any(|stage| stage.status.active()),
            PlanStatus::Closing => self.failed_step().is_none(),
            PlanStatus::Draft | PlanStatus::Stopped | PlanStatus::Done => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// Submitted: the user has to start it.
    #[default]
    Draft,
    Running,
    /// The user stopped it.
    Stopped,
    /// Every stage is done, and the steps of the end run.
    Closing,
    Done,
}

/// A stage as it goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStage {
    pub id: StageId,
    pub status: StageStatus,
    /// The branch where it works, in each repository.
    pub branch: String,
    /// Times that it started.
    pub attempt: u32,
    /// Why it failed, or was interrupted.
    pub error: Option<String>,
    /// What the user should know, although it is not a failure.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Who did it, or the last one that did.
    pub session: Option<SessionId>,
    pub agent: Option<AgentId>,
    /// Where it works, once it starts.
    pub repos: Vec<StageRepo>,
    pub started_at: Option<Millis>,
    pub ended_at: Option<Millis>,
    /// The checks of its last round, kept once its flow is closed.
    #[serde(default)]
    pub checks: Vec<Check>,
    /// What has checked each acceptance criterion of the stage, by its
    /// position in [`StageSpec::criteria`]. Missing ones are unverified.
    #[serde(default)]
    pub proofs: Vec<Proof>,
}

/// What has checked an acceptance criterion. Only the runs of the tests and
/// the answers of a review agent count: what an implementing agent says does not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    /// Nothing has checked it, or nothing that counts.
    #[default]
    Unverified,
    /// A test of the project passed, and it is this one.
    Tested { test: String },
    /// A review agent said that it is met, and on what it based that.
    Reviewed { basis: String },
    /// A review agent found that it is not met. It is a risk of the stage.
    Unmet { why: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStatus {
    #[default]
    Pending,
    /// Its worktrees are made, with the work of the stages it depends on.
    Preparing,
    /// See its [`Flow`](crate::Flow).
    Running,
    /// Whoever did it stopped before it finished.
    Interrupted,
    Done,
    Failed,
    /// It depends on one that failed.
    Blocked,
    Cancelled,
}

impl StageStatus {
    pub fn active(self) -> bool {
        matches!(self, Self::Preparing | Self::Running)
    }
}

/// Where a stage works on a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRepo {
    /// The user's checkout.
    pub root: PathBuf,
    pub name: String,
    pub worktree: PathBuf,
    /// Whether the stage was given a folder of it. Otherwise it is there to
    /// see the work of the stages it depends on.
    pub declared: bool,
    /// The commit where its own work starts.
    pub start: Option<String>,
    /// The commit that `bcode diff` compares with: `start`, or before what a
    /// checkpoint puts together.
    pub since: Option<String>,
    /// The last commit of its branch, once it is done.
    pub tip: Option<String>,
    /// The ones that it made.
    pub commits: Vec<CommitInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitInfo {
    pub id: String,
    /// The first line of its message.
    pub title: String,
}

/// A repository of the plan, and how the end of the plan goes in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRepo {
    pub root: PathBuf,
    pub name: String,
    /// The commit where the first stages start.
    pub base: Option<String>,
    /// The branch that gets the work: the user's, or the one of the PR.
    pub target: Option<String>,
    pub pr_base: Option<String>,
    /// The commit of `target` that the stages are merged into. None if the
    /// branch is new.
    pub from: Option<String>,
    /// Where they are merged.
    pub worktree: Option<PathBuf>,
    /// All of them together. `target` moves here only if every repository has one.
    pub result: Option<String>,
    /// The merge commits and the ones of the stages, for the user.
    pub commits: Vec<CommitInfo>,
    /// `target` has the work.
    pub integrated: bool,
    pub pushed: bool,
    /// Its address.
    pub pr: Option<String>,
    /// Why this one keeps the plan from going on.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishStep {
    pub kind: FinishKind,
    pub state: StepState,
    /// What came out of it, or why it failed.
    pub detail: Option<String>,
    /// Who works on it.
    pub agent: Option<AgentId>,
    /// When it failed, if it did: the next failure is another one.
    #[serde(default)]
    pub failed_at: Option<Millis>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    #[default]
    Pending,
    Running,
    Done,
    /// Nothing goes on until the user tries again.
    Failed,
}

/// In the order in which they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishKind {
    /// Of each stage, when it is approved.
    Commit,
    /// Puts the stages together, away from the user's branches.
    Merge,
    Tests,
    /// The user's branches get the work. Not something to choose: it is why
    /// the stages are merged.
    Integrate,
    Push,
    Pr,
    /// Removes the worktrees and the branches of the stages.
    Clean,
}

/// A branch or a worktree that was not removed, because something would be lost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub repo: String,
    pub branch: String,
    pub commit: Option<String>,
    /// The worktree, if what it has is not committed.
    pub worktree: Option<PathBuf>,
}

/// What removing the worktrees and branches of a plan did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleaned {
    pub kept: Vec<Kept>,
    /// The ones that were removed although nothing else has their commits.
    pub lost: Vec<Kept>,
}

/// A `plan.yml`, checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSpec {
    pub name: String,
    /// Empty if there is none, like the other texts.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Where the stages start. None for what is checked out.
    #[serde(default)]
    pub base: Option<String>,
    pub max_parallel: usize,
    /// For the stages that don't say something else.
    #[serde(default)]
    pub defaults: StageOptions,
    #[serde(default)]
    pub check_agents: CheckAgents,
    /// Solves the conflicts between stages.
    #[serde(default)]
    pub conflict_agent: AgentChoice,
    pub stages: Vec<StageSpec>,
    #[serde(default)]
    pub merge: MergeSpec,
    /// In the order in which they run, with everything that they need.
    pub finish: Vec<FinishKind>,
}

impl PlanSpec {
    pub fn stage(&self, id: &str) -> Option<&StageSpec> {
        self.stages.iter().find(|stage| stage.id == id)
    }

    pub fn has(&self, kind: FinishKind) -> bool {
        self.finish.contains(&kind)
    }
}

/// Who runs the checks that don't say it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CheckAgents {
    pub review: AgentChoice,
    pub tests: AgentChoice,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MergeSpec {
    /// The first ones to merge. The others go after them.
    pub order: Vec<StageId>,
    /// For whoever solves the conflicts at the end.
    pub instructions: String,
    /// The branch of the PR. None for one that says what the plan does.
    pub branch: Option<String>,
    /// Where the PR goes. None for the branch that was checked out.
    pub pr_base: Option<String>,
    pub pr_title: Option<String>,
    pub pr_body: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageSpec {
    pub id: StageId,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: StageKind,
    #[serde(default)]
    pub prompt: String,
    /// The aliases of the folders of the project that it changes. Empty for
    /// the primary one.
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub depends_on: Vec<StageId>,
    #[serde(default)]
    pub commit: CommitSpec,
    /// What the stage has to do, as sentences about its behavior that can be checked.
    #[serde(default)]
    pub criteria: Vec<String>,
    #[serde(default)]
    pub options: StageOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    #[default]
    Task,
    /// Only runs its checks, on the work of the stages it depends on.
    Checkpoint,
}

/// How the commits of a stage are called. For what is missing, the project
/// says who writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CommitSpec {
    /// In every repository.
    pub message: Option<String>,
    /// By the alias of a folder of the repository.
    pub messages: BTreeMap<String, String>,
}

/// How a stage is done. What is missing is up to the plan, and then to
/// better-code or the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageOptions {
    pub executor: Option<Executor>,
    pub agent: AgentChoice,
    /// Groups run one after the other; the steps of a group, at the same time.
    pub checks: Option<Vec<Vec<Step>>>,
    pub on_done: Option<OnDone>,
    pub max_rounds: Option<u32>,
    /// `claude --permission-mode`, for sessions.
    pub permission_mode: Option<String>,
    /// See [`ProjectConfig::compact_above`](crate::ProjectConfig).
    pub compact_above: Option<u8>,
    pub tests_by: Option<TestsBy>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Executor {
    /// Claude in a terminal: the user can talk to it.
    #[default]
    Session,
    /// An agent of any backend.
    Headless,
}

/// What happens when the checks of a stage find nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnDone {
    #[default]
    Auto,
    /// The user approves.
    Ask,
}

/// Who writes the tests of a stage with the check that does it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestsBy {
    #[default]
    Check,
    /// And the check looks for what is missing.
    Implementer,
}

/// Where the text of a plan comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanSource {
    /// The files that were saved with this name.
    Saved(String),
    Text {
        plan: String,
        /// The ones that it mentions, by the name that it uses.
        files: BTreeMap<String, String>,
    },
}

/// A plan that could be submitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanCheck {
    pub spec: PlanSpec,
    /// The stages that can run at the same time.
    pub waves: Vec<Vec<StageId>>,
    /// In which they are merged.
    pub order: Vec<StageId>,
    /// What the user should know before it starts.
    pub notices: Vec<String>,
}

/// What changes in a plan that is not a stage. See [`PlanSpec`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSettings {
    pub max_parallel: usize,
    pub defaults: StageOptions,
    pub check_agents: CheckAgents,
    pub conflict_agent: AgentChoice,
    pub merge: MergeSpec,
    pub finish: Vec<FinishKind>,
}

impl From<&PlanSpec> for PlanSettings {
    fn from(spec: &PlanSpec) -> Self {
        Self {
            max_parallel: spec.max_parallel,
            defaults: spec.defaults.clone(),
            check_agents: spec.check_agents.clone(),
            conflict_agent: spec.conflict_agent.clone(),
            merge: spec.merge.clone(),
            finish: spec.finish.clone(),
        }
    }
}

/// The acceptance criteria of one stage, to change them all at once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageCriteria {
    pub stage: StageId,
    pub criteria: Vec<String>,
}

/// Another agent for a stage. What is missing stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StageSwitch {
    pub executor: Option<Executor>,
    pub agent: AgentChoice,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_has_a_flow_that_no_session_has() {
        assert_eq!(PlanRef::stage("m9", "api").flow(), "m9/api");
        assert_eq!(PlanRef { plan: "m9".into(), stage: None }.flow(), "m9/");
    }

    #[test]
    fn the_steps_of_the_end_have_an_order() {
        use FinishKind::*;
        let mut steps = [Clean, Pr, Push, Integrate, Tests, Merge, Commit];
        steps.sort();
        assert_eq!(steps, [Commit, Merge, Tests, Integrate, Push, Pr, Clean]);
    }
}
