//! What the UI shows about plans.

pub mod graph;

use bc_domain::plan::{self as rules, Place, StageRun};
pub use bc_domain::waits::plan::{step_name, title, work_title};
use bc_proto::{
    AgentChoice, AgentStatus, Executor, FinishKind, Flow, Millis, Plan, PlanRef, PlanRepo, PlanStage,
    PlanStatus, Project, ProjectConfig, Snapshot, Stage, StageKind, StageStatus, Step, StepKind, StepState,
    TestsBy,
};

use super::flow::{self, count};
use super::{State, state};

/// What a stage is doing, whatever part of the state says so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Doing {
    /// With the titles of the stages that it waits for.
    Waiting(Vec<String>),
    Preparing,
    /// As its flow goes.
    Working(Stage),
    Asking,
    Permission,
    /// Its session ended its turn without being done, or shows a dialog.
    Turn,
    Stalled,
    Interrupted,
    Done,
    Failed,
    Blocked,
    Cancelled,
}

impl Doing {
    /// Whether it does not go on without the user.
    pub fn needs_user(&self) -> bool {
        match self {
            Doing::Working(stage) => matches!(stage, Stage::Stopped | Stage::AskChecks | Stage::Approval),
            Doing::Asking | Doing::Permission | Doing::Turn | Doing::Stalled => true,
            Doing::Interrupted | Doing::Failed => true,
            _ => false,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Doing::Waiting(after) if after.is_empty() => "Waiting".into(),
            Doing::Waiting(after) => format!("After {}", flow::some(after, 1)),
            Doing::Preparing => "Getting ready".into(),
            Doing::Working(Stage::Working) => "Working".into(),
            Doing::Working(stage) => flow::stage(*stage).into(),
            Doing::Asking => "Has a question".into(),
            Doing::Permission => State::Permission.describe(),
            Doing::Turn => State::Waiting.describe(),
            Doing::Stalled => "Needs another agent".into(),
            Doing::Interrupted => "Interrupted".into(),
            Doing::Done => "Done".into(),
            Doing::Failed => "Failed".into(),
            Doing::Blocked => "Blocked".into(),
            Doing::Cancelled => "Cancelled".into(),
        }
    }
}

pub fn doing(snapshot: &Snapshot, plan: &Plan, stage: &PlanStage) -> Doing {
    let work = PlanRef::stage(&plan.id, &stage.id);
    match stage.status {
        StageStatus::Pending => {
            let undone = |id: &&String| plan.stage(id).is_some_and(|s| s.status != StageStatus::Done);
            let after = plan.spec.stage(&stage.id).map(|spec| &*spec.depends_on).unwrap_or_default();
            Doing::Waiting(after.iter().filter(undone).map(|id| title(plan, id).to_owned()).collect())
        }
        StageStatus::Preparing => stuck(snapshot, &work).unwrap_or(Doing::Preparing),
        StageStatus::Running => stuck(snapshot, &work).unwrap_or_else(|| {
            Doing::Working(snapshot.flow(&work.flow()).map_or(Stage::Working, |flow| flow.stage))
        }),
        StageStatus::Interrupted => Doing::Interrupted,
        StageStatus::Done => Doing::Done,
        StageStatus::Failed => Doing::Failed,
        StageStatus::Blocked => Doing::Blocked,
        StageStatus::Cancelled => Doing::Cancelled,
    }
}

/// Whether somebody who does some work of a plan can't go on without the user.
pub fn stuck(snapshot: &Snapshot, work: &PlanRef) -> Option<Doing> {
    let of_session = |id: &String| snapshot.session(id).and_then(|session| session.plan.as_ref());
    let of_agent = |id: &String| snapshot.agent(id).and_then(|agent| agent.plan.as_ref());
    let mut questions = snapshot.questions.iter();
    if questions.any(|q| {
        q.agent.as_ref().and_then(of_agent).or(q.session.as_ref().and_then(of_session)) == Some(work)
    }) {
        return Some(Doing::Asking);
    }
    let mut sessions = snapshot.sessions.iter().filter(|s| s.running() && s.plan.as_ref() == Some(work));
    // Also if the user looked at it: the stage is not done by that.
    if let Some(session) = sessions.find(|session| super::stopped(snapshot, session)) {
        return Some(if state(session) == State::Permission { Doing::Permission } else { Doing::Turn });
    }
    let mut agents = snapshot.agents.iter().filter(|agent| agent.plan.as_ref() == Some(work));
    agents.any(|agent| matches!(agent.status, AgentStatus::Stalled { .. })).then_some(Doing::Stalled)
}

/// How a stage is done, with what the plan and the project decide for it.
pub fn run(plan: &Plan, stage: &str, project: Option<&Project>, config: &ProjectConfig) -> Option<StageRun> {
    let place = |folder: &bc_proto::Folder| Place {
        alias: folder.alias.clone(),
        primary: folder.primary,
        path: folder.path.clone(),
        repo: None,
    };
    let places: Vec<_> = project.into_iter().flat_map(|project| &project.folders).map(place).collect();
    rules::resolve(&plan.spec, stage, config, &places)
}

/// Who does a stage, e.g. "codex · gpt-5".
pub fn worker(run: &StageRun) -> String {
    match (run.kind, run.executor) {
        (StageKind::Checkpoint, _) => "Only checks".into(),
        (_, Executor::Session) => match &run.agent.model {
            Some(model) => format!("Session · {model}"),
            None => "Session".into(),
        },
        (_, Executor::Headless) => {
            let AgentChoice { backend, model, .. } = &run.agent;
            let backend = backend.as_deref().unwrap_or("claude");
            model.as_ref().map_or_else(|| backend.to_owned(), |model| format!("{backend} · {model}"))
        }
    }
}

/// Whether a stage can still be changed.
pub fn is_editable(plan: &Plan, stage: &PlanStage) -> bool {
    let over = matches!(plan.status, PlanStatus::Closing | PlanStatus::Done);
    !over && !stage.status.active() && stage.status != StageStatus::Done
}

/// Whether somebody else can do a stage.
pub fn is_switchable(plan: &Plan, stage: &PlanStage) -> bool {
    let over = matches!(plan.status, PlanStatus::Closing | PlanStatus::Done);
    !over && stage.status != StageStatus::Done
}

/// Whether there is something to try again in a stage.
pub fn is_retryable(stage: &PlanStage) -> bool {
    use StageStatus::*;
    matches!(stage.status, Failed | Interrupted | Cancelled | Blocked)
}

/// Whether a stage can be taken out of the plan while it goes on.
pub fn is_stoppable(plan: &Plan, stage: &PlanStage) -> bool {
    use StageStatus::*;
    plan.status == PlanStatus::Running && matches!(stage.status, Pending | Blocked | Preparing | Running)
}

pub fn done(plan: &Plan) -> usize {
    plan.stages.iter().filter(|stage| stage.status == StageStatus::Done).count()
}

fn progress(plan: &Plan) -> String {
    format!("{} of {} done", done(plan), count(plan.stages.len(), "stage"))
}

/// What the plan does, in a line.
pub fn describe(snapshot: &Snapshot, plan: &Plan) -> String {
    let progress = progress(plan);
    match plan.status {
        PlanStatus::Draft => format!("Not started · {}", count(plan.stages.len(), "stage")),
        PlanStatus::Stopped => format!("Stopped · {progress}"),
        PlanStatus::Running => {
            let states: Vec<_> = plan.stages.iter().map(|stage| doing(snapshot, plan, stage)).collect();
            let waits = states.iter().filter(|doing| doing.needs_user()).count();
            let works = plan.stages.iter().filter(|stage| stage.status.active()).count();
            match (waits, works) {
                (0, 0) => progress,
                (0, works) => format!("{progress} · {works} running"),
                (1, _) => format!("{progress} · 1 needs you"),
                (waits, _) => format!("{progress} · {waits} need you"),
            }
        }
        PlanStatus::Closing => match plan.finish.iter().find(|step| step.state != StepState::Done) {
            Some(step) if step.state == StepState::Failed => {
                format!("Failed: {}", step_name(step.kind).to_lowercase())
            }
            Some(step) => step_doing(step.kind).to_owned(),
            None => "Finishing".into(),
        },
        PlanStatus::Done => match arrived(plan) {
            Some(place) => format!("Done · {place}"),
            None => "Done".into(),
        },
    }
}

/// Where the work ended up, e.g. "in main of api and web".
fn arrived(plan: &Plan) -> Option<String> {
    let repos: Vec<_> = plan.repos.iter().filter(|repo| repo.integrated).collect();
    let target = repos.first()?.target.as_deref()?;
    let names: Vec<_> = repos.iter().map(|repo| &*repo.name).collect();
    let place = match names.as_slice() {
        [one] => (*one).to_owned(),
        [one, other] => format!("{one} and {other}"),
        all => format!("{} repositories", all.len()),
    };
    let same = repos.iter().all(|repo| repo.target.as_deref() == Some(target));
    Some(if same { format!("in {target} of {place}") } else { format!("in {place}") })
}

/// Whether something of it does not go on without the user.
pub fn needs_user(snapshot: &Snapshot, plan: &Plan) -> bool {
    match plan.status {
        PlanStatus::Draft => true,
        PlanStatus::Running => plan.stages.iter().any(|stage| doing(snapshot, plan, stage).needs_user()),
        PlanStatus::Closing => {
            let end = PlanRef { plan: plan.id.clone(), stage: None };
            let asks = snapshot.flow(&end.flow()).is_some_and(Flow::needs_user);
            plan.failed_step().is_some() || asks || stuck(snapshot, &end).is_some()
        }
        PlanStatus::Stopped | PlanStatus::Done => false,
    }
}

fn step_doing(kind: FinishKind) -> &'static str {
    match kind {
        FinishKind::Commit => "Committing",
        FinishKind::Merge => "Merging the stages",
        FinishKind::Tests => "Testing it all together",
        FinishKind::Integrate => "Moving the branches",
        FinishKind::Push => "Pushing",
        FinishKind::Pr => "Opening the pull requests",
        FinishKind::Clean => "Cleaning up",
    }
}

/// What a step is for, for who has to choose it.
pub fn step_help(kind: FinishKind) -> &'static str {
    match kind {
        FinishKind::Commit => "Every stage leaves its work in commits of its own branch.",
        FinishKind::Merge => "Your branches get the work of all the stages, in every repository or in none.",
        FinishKind::Tests => "Before your branches move, with the work of all the stages.",
        FinishKind::Integrate => "Your branches get the work, in every repository or in none.",
        FinishKind::Push => "The branches go to their remotes.",
        FinishKind::Pr => "The work goes to a new branch, with a pull request in every repository.",
        FinishKind::Clean => "Removes the worktrees and the branches of the stages.",
    }
}

/// Who writes the tests, for who has to choose it.
pub fn tests_by_name(by: TestsBy) -> &'static str {
    match by {
        TestsBy::Check => "Tests agent only",
        TestsBy::Implementer => "Implementer, then tests agent",
    }
}

/// Whether some of the checks is the one of the tests. Only then does who
/// writes them say anything.
pub fn has_tests(checks: &[Vec<Step>]) -> bool {
    checks.iter().flatten().any(|step| step.kind == StepKind::Tests)
}

/// Whether a stage of the plan that is done by an agent has the tests check.
pub fn plan_has_tests(plan: &Plan, project: Option<&Project>, config: &ProjectConfig) -> bool {
    let tasks = |stage: &&bc_proto::StageSpec| stage.kind == StageKind::Task;
    plan.spec
        .stages
        .iter()
        .filter(tasks)
        .any(|stage| run(plan, &stage.id, project, config).is_some_and(|run| has_tests(&run.checks)))
}

/// How far the end of the plan got in a repository.
pub fn repo_state(plan: &Plan, repo: &PlanRepo) -> String {
    let target = repo.target.as_deref().unwrap_or("its branch");
    if repo.pr.is_some() {
        return "Its pull request is open".into();
    }
    if repo.pushed {
        return format!("{target} was pushed");
    }
    if repo.integrated {
        return format!("{target} has the work");
    }
    if repo.problem.is_some() {
        return "Keeps the plan from going on".into();
    }
    match (&repo.result, plan.status) {
        (Some(_), _) => format!("Merged; {target} has not moved"),
        (None, PlanStatus::Closing) => "Being merged".into(),
        (None, PlanStatus::Done) => "Nothing changed here".into(),
        (None, _) if repo.target.is_none() => "The stages stay in their branches".into(),
        (None, _) => format!("Goes to {target} when every stage is done"),
    }
}

/// The steps that the user chooses, in order.
pub const STEPS: [FinishKind; 6] = [
    FinishKind::Commit,
    FinishKind::Merge,
    FinishKind::Tests,
    FinishKind::Push,
    FinishKind::Pr,
    FinishKind::Clean,
];

/// Adds a step of the end with the ones that it needs, or takes it out with
/// the ones that need it.
pub fn set_step(finish: &mut Vec<FinishKind>, kind: FinishKind, on: bool) {
    use FinishKind::*;
    if on {
        let needed: &[_] = match kind {
            Merge | Tests => &[Commit, Merge],
            Push => &[Commit, Merge],
            Pr => &[Commit, Merge, Push],
            Commit | Integrate | Clean => &[],
        };
        finish.extend(needed.iter().copied().chain([kind]));
    } else {
        let gone: &[_] = match kind {
            Commit => &[Merge, Tests, Integrate, Push, Pr],
            Merge => &[Tests, Integrate, Push, Pr],
            Push => &[Pr],
            Tests | Integrate | Pr | Clean => &[],
        };
        finish.retain(|step| *step != kind && !gone.contains(step));
    }
    finish.sort();
    finish.dedup();
}

/// How many stages chose by themselves another agent for the checks of a kind.
pub fn with_other_agent(plan: &Plan, kind: StepKind, choice: &AgentChoice) -> usize {
    let other = |step: &Step| {
        step.kind == kind && step.choice != AgentChoice::default() && step.choice.backend != choice.backend
    };
    let pending = |id: &str| plan.stage(id).is_some_and(|stage| is_editable(plan, stage));
    let stages = plan.spec.stages.iter().filter(|stage| pending(&stage.id));
    stages.filter(|s| s.options.checks.iter().flatten().flatten().any(other)).count()
}

/// The start of the id of a commit.
pub fn short(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

/// How long something took, e.g. "1h 5m".
pub fn took(millis: Millis) -> String {
    match millis.max(0) / 1000 {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s => format!("{}h {}m", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
pub mod tests {
    use bc_domain::waits::plan::{wait_message, waits_since};
    use bc_proto::{Activity, FinishStep, PlanSpec, StageSpec};

    use super::super::flow::tests::flow as some_flow;
    use super::super::tests::{agent, question, session};
    use super::*;

    /// Only a plan with a stage that has the tests check says who writes them.
    #[test]
    fn the_tests_choice_is_shown_only_with_the_tests_check() {
        let config = ProjectConfig::default();
        let mut plan = plan("orders", PlanStatus::Draft);
        // Without checks of its own, a stage runs the ones of the project.
        plan.spec.defaults.checks = Some(vec![]);
        assert!(!has_tests(&[]) && !plan_has_tests(&plan, None, &config));
        plan.spec.stages[1].options.checks = Some(vec![vec![Step::new(StepKind::Review)]]);
        assert!(!plan_has_tests(&plan, None, &config), "a review is not the tests");
        plan.spec.stages[1].options.checks = Some(vec![vec![Step::new(StepKind::Tests)]]);
        assert!(plan_has_tests(&plan, None, &config));
        plan.spec.stages[1].options.checks = None;
        plan.spec.defaults.checks = Some(vec![vec![Step::new(StepKind::Tests)]]);
        assert!(plan_has_tests(&plan, None, &config), "the plan's default counts too");
        plan.spec.stages[0].kind = StageKind::Checkpoint;
        plan.spec.stages[1].kind = StageKind::Checkpoint;
        plan.spec.stages[2].kind = StageKind::Checkpoint;
        assert!(!plan_has_tests(&plan, None, &config), "a checkpoint has no tests of its own");
    }

    /// `a`, `b` after it and `c` after both, in api and web.
    pub fn plan(id: &str, status: PlanStatus) -> Plan {
        let stage = |id: &str, after: &[&str]| StageSpec {
            id: id.into(),
            title: format!("Stage {id}"),
            prompt: format!("Do {id}"),
            depends_on: after.iter().map(|id| id.to_string()).collect(),
            ..StageSpec::default()
        };
        use FinishKind::*;
        let spec = PlanSpec {
            name: id.into(),
            title: "Ship the cart".into(),
            description: String::new(),
            base: None,
            max_parallel: 2,
            defaults: Default::default(),
            check_agents: Default::default(),
            conflict_agent: Default::default(),
            stages: vec![stage("a", &[]), stage("b", &["a"]), stage("c", &["a", "b"])],
            merge: Default::default(),
            finish: vec![Commit, Merge, Tests, Integrate, Clean],
        };
        let repo = |name: &str| PlanRepo {
            root: format!("/work/{name}").into(),
            name: name.into(),
            base: None,
            target: Some("main".into()),
            pr_base: None,
            from: None,
            worktree: None,
            result: None,
            commits: vec![],
            integrated: false,
            pushed: false,
            pr: None,
            problem: None,
        };
        let step =
            |kind| FinishStep { kind, state: StepState::Pending, detail: None, agent: None, failed_at: None };
        Plan {
            id: id.into(),
            project: 1,
            stages: spec
                .stages
                .iter()
                .map(|s| PlanStage {
                    id: s.id.clone(),
                    branch: format!("wip/{}", s.id),
                    ..Default::default()
                })
                .collect(),
            repos: vec![repo("api"), repo("web")],
            finish: [Merge, Tests, Integrate, Clean].map(step).to_vec(),
            spec,
            status,
            created_at: 5,
            started_at: None,
            ended_at: None,
        }
    }

    /// With the status of each stage.
    pub fn running(id: &str, stages: [StageStatus; 3]) -> Plan {
        let mut plan = plan(id, PlanStatus::Running);
        for (stage, status) in plan.stages.iter_mut().zip(stages) {
            stage.status = status;
            stage.ended_at = (!status.active()).then_some(9);
        }
        plan
    }

    /// The flow of a stage.
    pub fn stage_flow(plan: &str, stage: &str, at: Stage) -> Flow {
        let of = PlanRef::stage(plan, stage);
        Flow { id: of.flow(), session: None, plan: Some(of), ..some_flow("x", at) }
    }

    fn see(snapshot: &Snapshot, plan: &Plan) -> Vec<String> {
        plan.stages.iter().map(|stage| doing(snapshot, plan, stage).label()).collect()
    }

    #[test]
    fn a_stage_says_what_it_waits_for() {
        use StageStatus::*;
        let mut snapshot = Snapshot::default();
        let plan = running("m", [Running, Pending, Pending]);
        assert_eq!(see(&snapshot, &plan), ["Working", "After Stage a", "After Stage a and 1 more"]);
        snapshot.flows = vec![stage_flow("m", "a", Stage::Checking)];
        assert_eq!(see(&snapshot, &plan)[0], "Checking");
        assert!(!needs_user(&snapshot, &plan));
        snapshot.flows = vec![stage_flow("m", "a", Stage::Approval)];
        assert_eq!(see(&snapshot, &plan)[0], "To approve");
        assert!(needs_user(&snapshot, &plan));
        assert_eq!(describe(&snapshot, &plan), "0 of 3 stages done · 1 needs you");
    }

    #[test]
    fn what_stops_a_stage_goes_first() {
        use StageStatus::*;
        let plan = running("m", [Running, Running, Preparing]);
        let of = |stage: &str| Some(PlanRef::stage("m", stage));
        let mut asks = agent("x", None, AgentStatus::Running);
        asks.plan = of("a");
        let mut permission = session("s", 1, Activity::Permission);
        permission.plan = of("b");
        let mut stalled = agent(
            "y",
            None,
            AgentStatus::Stalled { reason: bc_proto::StallReason::Silent, detail: "".into() },
        );
        stalled.plan = of("c");
        let snapshot = Snapshot {
            agents: vec![asks, stalled],
            sessions: vec![permission],
            questions: vec![question(1, None, Some("x"))],
            ..Snapshot::default()
        };
        assert_eq!(see(&snapshot, &plan), ["Has a question", "Needs permission", "Needs another agent"]);
    }

    /// Claude Code asks whether to trust a folder before it says anything.
    #[test]
    fn a_session_that_waits_stops_its_stage_unless_the_checks_run() {
        use StageStatus::*;
        let plan = running("m", [Running, Pending, Pending]);
        let mut waiting = session("s", 1, Activity::Waiting);
        waiting.plan = Some(PlanRef::stage("m", "a"));
        let mut snapshot = Snapshot { sessions: vec![waiting], ..Snapshot::default() };
        assert_eq!(see(&snapshot, &plan)[0], "Waiting for you");
        snapshot.sessions[0].live.seen = true;
        assert_eq!(see(&snapshot, &plan)[0], "Waiting for you", "to look at it does not finish the stage");
        let work = PlanRef::stage("m", "a");
        let flow = Flow { id: work.flow(), plan: Some(work), ..some_flow("s", Stage::Checking) };
        snapshot.flows = vec![flow];
        assert_eq!(see(&snapshot, &plan)[0], "Checking");
    }

    #[test]
    fn a_plan_waits_for_its_start_and_for_what_failed() {
        use StageStatus::*;
        let draft = plan("m", PlanStatus::Draft);
        assert_eq!(waits_since(&draft), Some(5));
        assert_eq!(wait_message(&draft), "It is ready to start, with 3 stages.");

        let mut failed = running("m", [Failed, Interrupted, Blocked]);
        failed.stages[0].error = Some("boom\nmore".into());
        assert_eq!(waits_since(&failed), Some(9));
        assert_eq!(wait_message(&failed), "“Stage a” failed: boom\n“Stage b” was interrupted");
        assert_eq!(waits_since(&running("m", [Done, Running, Pending])), None);

        let mut closing = plan("m", PlanStatus::Closing);
        assert_eq!(waits_since(&closing), None);
        assert_eq!(describe(&Snapshot::default(), &closing), "Merging the stages");
        closing.finish[0].state = StepState::Failed;
        closing.finish[0].detail = Some("web has changes".into());
        assert_eq!(waits_since(&closing), Some(5));
        assert_eq!(wait_message(&closing), "Merge the stages: web has changes");
        assert_eq!(describe(&Snapshot::default(), &closing), "Failed: merge the stages");
    }

    #[test]
    fn a_plan_that_ended_says_where_its_work_is() {
        let mut plan = plan("m", PlanStatus::Done);
        assert_eq!(describe(&Snapshot::default(), &plan), "Done");
        plan.repos.iter_mut().for_each(|repo| repo.integrated = true);
        assert_eq!(describe(&Snapshot::default(), &plan), "Done · in main of api and web");
        plan.repos[1].target = Some("dev".into());
        assert_eq!(describe(&Snapshot::default(), &plan), "Done · in api and web");
        assert_eq!(repo_state(&plan, &plan.repos[1]), "dev has the work");
    }

    #[test]
    fn what_can_be_done_with_a_stage() {
        use StageStatus::*;
        let plan = running("m", [Done, Running, Blocked]);
        let see = |can: fn(&Plan, &PlanStage) -> bool| {
            plan.stages.iter().map(|stage| can(&plan, stage)).collect::<Vec<_>>()
        };
        assert_eq!(see(is_editable), [false, false, true]);
        assert_eq!(see(|_, stage| is_retryable(stage)), [false, false, true]);
        assert_eq!(see(is_stoppable), [false, true, true]);
    }

    #[test]
    fn the_steps_of_the_end_bring_what_they_need() {
        use FinishKind::*;
        let mut finish = vec![];
        set_step(&mut finish, Pr, true);
        assert_eq!(finish, [Commit, Merge, Push, Pr]);
        set_step(&mut finish, Tests, true);
        set_step(&mut finish, Push, false);
        assert_eq!(finish, [Commit, Merge, Tests]);
        set_step(&mut finish, Clean, true);
        set_step(&mut finish, Merge, false);
        assert_eq!(finish, [Commit, Clean]);
    }

    #[test]
    fn times_are_short() {
        assert_eq!([5_000, 65_000, 3_900_000].map(took), ["5s", "1m", "1h 5m"]);
    }
}
