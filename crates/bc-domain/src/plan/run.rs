//! How the stages of a plan go on. It is told what happened to each one, and
//! says which ones can begin.

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{
    FinishKind, FinishStep, Millis, Plan, PlanId, PlanRepo, PlanSpec, PlanStage, PlanStatus, ProjectId,
    StageId, StageStatus, StepState,
};

use super::graph::dependents;
use super::names::stage_branches;

/// A plan that waits for the user to start it.
pub fn create(id: PlanId, project: ProjectId, spec: PlanSpec, repos: Vec<PlanRepo>, now: Millis) -> Plan {
    let branches = stage_branches(&id, &spec);
    let stages = spec.stages.iter().zip(branches);
    let stages =
        stages.map(|(stage, branch)| PlanStage { id: stage.id.clone(), branch, ..Default::default() });
    Plan {
        stages: stages.collect(),
        finish: finish_steps(&spec),
        id,
        project,
        spec,
        status: PlanStatus::Draft,
        repos,
        created_at: now,
        started_at: None,
        ended_at: None,
    }
}

/// The ones that run once every stage is done.
pub(super) fn finish_steps(spec: &PlanSpec) -> Vec<FinishStep> {
    // Each stage has its own commits.
    let kinds = spec.finish.iter().filter(|kind| **kind != FinishKind::Commit);
    kinds
        .map(|kind| FinishStep { kind: *kind, state: StepState::Pending, detail: None, agent: None })
        .collect()
}

/// Starts a plan, or goes on with one that was stopped. If all its stages were
/// already done, what follows is its end.
pub fn start(plan: &mut Plan, now: Millis) -> Result<()> {
    let label = plan.label();
    match plan.status {
        PlanStatus::Draft | PlanStatus::Stopped => {}
        PlanStatus::Running | PlanStatus::Closing => bail!("\"{label}\" is already running"),
        PlanStatus::Done => bail!("\"{label}\" is already done"),
    }
    ensure!(
        !plan.stages.iter().any(|stage| stage.status.active()),
        "some stages of \"{label}\" are still stopping: try again in a moment"
    );
    plan.status = PlanStatus::Running;
    plan.started_at.get_or_insert(now);
    plan.ended_at = None;
    for stage in plan.stages.iter_mut().filter(|stage| stage.status == StageStatus::Cancelled) {
        wait(stage);
    }
    block_again(plan, None);
    close_if_done(plan, now);
    Ok(())
}

/// The stages that can begin now, in the order of the plan.
pub fn ready(plan: &Plan) -> Vec<StageId> {
    if plan.status != PlanStatus::Running {
        return vec![];
    }
    let active = plan.stages.iter().filter(|stage| stage.status.active()).count();
    let is_done = |id: &StageId| plan.stage(id).is_some_and(|stage| stage.status == StageStatus::Done);
    let can_begin = |stage: &&PlanStage| {
        let spec = plan.spec.stage(&stage.id);
        stage.status == StageStatus::Pending && spec.is_some_and(|spec| spec.depends_on.iter().all(is_done))
    };
    let ready = plan.stages.iter().filter(can_begin).map(|stage| stage.id.clone());
    ready.take(plan.spec.max_parallel.saturating_sub(active)).collect()
}

/// One of the [`ready`] stages begins.
pub fn begin(plan: &mut Plan, stage: &str, now: Millis) -> Result<()> {
    ensure!(plan.status == PlanStatus::Running, "\"{}\" is not running", plan.label());
    let stage = find(plan, stage)?;
    ensure!(
        stage.status == StageStatus::Pending,
        "stage {} cannot begin: it is {}",
        stage.id,
        name(stage.status)
    );
    stage.status = StageStatus::Preparing;
    stage.attempt += 1;
    stage.error = None;
    stage.started_at = Some(now);
    stage.ended_at = None;
    Ok(())
}

/// The worktrees of the stage are ready.
pub fn running(plan: &mut Plan, stage: &str) {
    if let Some(stage) = plan.stage_mut(stage).filter(|stage| stage.status == StageStatus::Preparing) {
        stage.status = StageStatus::Running;
    }
}

/// The stage finished. The plan closes after the last one. Nothing changes if
/// it was not active.
pub fn done(plan: &mut Plan, stage: &str, now: Millis) {
    let Some(stage) = plan.stage_mut(stage).filter(|stage| stage.status.active()) else { return };
    stage.status = StageStatus::Done;
    stage.error = None;
    stage.ended_at = Some(now);
    close_if_done(plan, now);
}

/// The stage ended without finishing: `status` says how. What depends on it
/// is blocked, or just waits if the user cancelled it. Nothing changes if it
/// was not active.
pub fn failed(plan: &mut Plan, stage: &str, status: StageStatus, error: &str, now: Millis) {
    let id = stage;
    let Some(stage) = plan.stage_mut(id).filter(|stage| stage.status.active()) else { return };
    stage.status = status;
    stage.error = Some(error.to_owned()).filter(|error| !error.is_empty());
    stage.ended_at = Some(now);
    if status != StageStatus::Cancelled {
        block(plan, id, None);
    }
}

/// Stops a stage, or the whole plan. The active ones, which are returned, go
/// on until the caller stops them and says that they [`failed`].
pub fn cancel(plan: &mut Plan, stage: Option<&str>, now: Millis) -> Result<Vec<StageId>> {
    let label = plan.label();
    match plan.status {
        PlanStatus::Draft => bail!("\"{label}\" has not started"),
        PlanStatus::Closing | PlanStatus::Done => bail!("the stages of \"{label}\" are already done"),
        PlanStatus::Stopped if stage.is_none() => bail!("\"{label}\" is already stopped"),
        PlanStatus::Running | PlanStatus::Stopped => {}
    }
    let waits = |stage: &PlanStage| matches!(stage.status, StageStatus::Pending | StageStatus::Blocked);
    let stop = |stage: &mut PlanStage| {
        stage.status = StageStatus::Cancelled;
        stage.error = None;
    };
    if let Some(id) = stage {
        let stage = find(plan, id)?;
        if stage.status.active() {
            return Ok(vec![stage.id.clone()]);
        }
        ensure!(waits(stage), "stage {id} is {}: there is nothing to stop", name(stage.status));
        stop(stage);
        return Ok(vec![]);
    }
    plan.status = PlanStatus::Stopped;
    plan.ended_at = Some(now);
    plan.stages.iter_mut().filter(|stage| waits(stage)).for_each(stop);
    let active = plan.stages.iter().filter(|stage| stage.status.active());
    Ok(active.map(|stage| stage.id.clone()).collect())
}

/// Gives another chance to a stage that did not finish, and to the ones that
/// it blocked. A stopped plan goes on, with all its stages.
pub fn retry(plan: &mut Plan, stage: &str, now: Millis) -> Result<()> {
    let id = stage;
    let status = find(plan, id)?.status;
    ensure!(
        matches!(
            status,
            StageStatus::Failed | StageStatus::Interrupted | StageStatus::Cancelled | StageStatus::Blocked
        ),
        "stage {id} is {}: there is nothing to try again",
        name(status)
    );
    if plan.status == PlanStatus::Stopped {
        start(plan, now)?;
    }
    wait(find(plan, id)?);
    block_again(plan, Some(id));
    Ok(())
}

fn find<'a>(plan: &'a mut Plan, stage: &str) -> Result<&'a mut PlanStage> {
    plan.stage_mut(stage).with_context(|| format!("there is no stage \"{stage}\""))
}

/// What the user calls it.
pub(super) fn name(status: StageStatus) -> &'static str {
    match status {
        StageStatus::Pending => "waiting for its turn",
        StageStatus::Preparing | StageStatus::Running => "running",
        StageStatus::Interrupted => "interrupted",
        StageStatus::Done => "done",
        StageStatus::Failed => "failed",
        StageStatus::Blocked => "blocked",
        StageStatus::Cancelled => "cancelled",
    }
}

fn wait(stage: &mut PlanStage) {
    stage.status = StageStatus::Pending;
    stage.error = None;
    stage.ended_at = None;
}

/// Blocks what waits for a stage that failed, except this one.
fn block(plan: &mut Plan, stage: &str, except: Option<&str>) {
    for id in dependents(&plan.spec, stage) {
        let waiting = |other: &&mut PlanStage| other.status == StageStatus::Pending;
        if let Some(other) = plan.stage_mut(&id).filter(waiting).filter(|_| Some(id.as_str()) != except) {
            other.status = StageStatus::Blocked;
            other.error = Some(format!("It depends on {stage}, which did not finish."));
        }
    }
}

/// Finds out again which stages are blocked, after something changed.
/// `except` waits anyway: the user asked for it.
pub(super) fn block_again(plan: &mut Plan, except: Option<&str>) {
    plan.stages.iter_mut().filter(|stage| stage.status == StageStatus::Blocked).for_each(wait);
    let broken = |stage: &&PlanStage| matches!(stage.status, StageStatus::Failed | StageStatus::Interrupted);
    let broken: Vec<_> = plan.stages.iter().filter(broken).map(|stage| stage.id.clone()).collect();
    for id in broken {
        block(plan, &id, except);
    }
}

fn close_if_done(plan: &mut Plan, now: Millis) {
    let done = plan.stages.iter().all(|stage| stage.status == StageStatus::Done);
    if plan.status != PlanStatus::Running || !done {
        return;
    }
    if plan.finish.is_empty() {
        plan.status = PlanStatus::Done;
        plan.ended_at = Some(now);
    } else {
        plan.status = PlanStatus::Closing;
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{draft, fails, started};
    use super::*;

    const CHAIN: &str = "name: p\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p, depends_on: [a]}\n\
                         - {id: c, prompt: p, depends_on: [b]}\n- {id: other, prompt: p}\n";

    fn status(plan: &Plan, stage: &str) -> StageStatus {
        plan.stage(stage).unwrap().status
    }

    fn fail(plan: &mut Plan, stage: &str) {
        failed(plan, stage, StageStatus::Failed, "boom", 9);
    }

    fn go(plan: &mut Plan, stage: &str) {
        begin(plan, stage, 5).unwrap();
        running(plan, stage);
    }

    /// TestScheduler of the Go version.
    #[test]
    fn stages_run_when_their_turn_comes() {
        let mut plan = started(
            "name: x\nmax_parallel: 2\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p, depends_on: [a]}\n\
             - {id: c, prompt: p, depends_on: [a]}\n- {id: d, prompt: p, depends_on: [a]}\n\
             - {id: e, prompt: p, depends_on: [b]}\n",
        );
        let plan = &mut plan;
        assert_eq!(ready(plan), ["a"]);
        go(plan, "a");
        assert_eq!(ready(plan), [""; 0]);
        done(plan, "a", 6);
        assert_eq!(ready(plan), ["b", "c"], "only two at the same time");
        go(plan, "b");
        begin(plan, "c", 5).unwrap();
        assert_eq!(ready(plan), [""; 0]);
        fail(plan, "b");
        assert_eq!((status(plan, "b"), status(plan, "e")), (StageStatus::Failed, StageStatus::Blocked));
        assert_eq!(ready(plan), ["d"], "the ones that do not depend on it go on");
        retry(plan, "b", 7).unwrap();
        assert_eq!(status(plan, "e"), StageStatus::Pending);
        fails(retry(plan, "a", 7), "stage a is done");
        go(plan, "b");
        for stage in ["b", "c"] {
            failed(plan, stage, StageStatus::Interrupted, "better-code stopped", 8);
        }
        assert_eq!(
            (status(plan, "b"), status(plan, "c")),
            (StageStatus::Interrupted, StageStatus::Interrupted)
        );
        assert_eq!(status(plan, "e"), StageStatus::Blocked);
        assert_eq!(plan.status, PlanStatus::Running);
        cancel(plan, None, 9).unwrap();
        assert_eq!(ready(plan), [""; 0]);
    }

    /// TestSnapshotIsACopy of the Go version: a plan that is submitted waits.
    #[test]
    fn a_new_plan_waits_for_the_user() {
        let plan = draft(CHAIN);
        assert_eq!((plan.status, plan.started_at, ready(&plan)), (PlanStatus::Draft, None, vec![]));
        assert_eq!(plan.stages[1].branch, "wip/p-b");
        assert!(plan.stages.iter().all(|stage| stage.status == StageStatus::Pending && stage.attempt == 0));
    }

    /// TestFinishState of the Go version: which steps there are.
    #[test]
    fn the_end_starts_after_the_last_stage() {
        use FinishKind::*;
        let mut plan = started(
            "name: x\nfinish: [commit, merge, pr]\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p}\n",
        );
        assert_eq!(
            plan.finish.iter().map(|step| step.kind).collect::<Vec<_>>(),
            [Merge, Integrate, Push, Pr]
        );
        go(&mut plan, "a");
        go(&mut plan, "b");
        done(&mut plan, "a", 6);
        assert_eq!(plan.status, PlanStatus::Running);
        done(&mut plan, "b", 7);
        assert_eq!((plan.status, plan.ended_at), (PlanStatus::Closing, None));
        fails(cancel(&mut plan, None, 8), "already done");
        fails(start(&mut plan, 8), "already running");
    }

    #[test]
    fn a_plan_without_an_end_is_just_done() {
        for finish in ["[]", "[commit]"] {
            let mut plan = started(&format!("name: x\nfinish: {finish}\nstages:\n- {{id: a, prompt: p}}\n"));
            go(&mut plan, "a");
            done(&mut plan, "a", 7);
            assert_eq!((plan.status, plan.ended_at), (PlanStatus::Done, Some(7)));
            fails(start(&mut plan, 8), "already done");
        }
    }

    #[test]
    fn a_stage_remembers_its_attempts() {
        let mut plan = started(CHAIN);
        assert_eq!((plan.status, plan.started_at), (PlanStatus::Running, Some(1)));
        go(&mut plan, "a");
        fails(begin(&mut plan, "a", 6), "stage a cannot begin: it is running");
        fails(begin(&mut plan, "z", 6), "there is no stage \"z\"");
        fail(&mut plan, "a");
        let stage = plan.stage("a").unwrap();
        assert_eq!((stage.attempt, stage.error.as_deref(), stage.ended_at), (1, Some("boom"), Some(9)));
        retry(&mut plan, "a", 10).unwrap();
        begin(&mut plan, "a", 11).unwrap();
        let stage = plan.stage("a").unwrap();
        assert_eq!((stage.status, stage.attempt), (StageStatus::Preparing, 2));
        assert_eq!((stage.error.as_deref(), stage.started_at, stage.ended_at), (None, Some(11), None));
    }

    /// The scheduling of TestEngineApprovalFailureRetry of the Go version.
    #[test]
    fn a_failure_blocks_everything_after_it() {
        let mut plan = started(CHAIN);
        go(&mut plan, "a");
        fail(&mut plan, "a");
        assert_eq!((status(&plan, "b"), status(&plan, "c")), (StageStatus::Blocked, StageStatus::Blocked));
        assert_eq!(status(&plan, "other"), StageStatus::Pending);
        assert_eq!(plan.stage("c").unwrap().error.as_deref(), Some("It depends on a, which did not finish."));
        retry(&mut plan, "a", 10).unwrap();
        assert_eq!((status(&plan, "b"), status(&plan, "c")), (StageStatus::Pending, StageStatus::Pending));
        assert_eq!(plan.stage("c").unwrap().error, None);
    }

    #[test]
    fn a_stage_stays_blocked_by_another_failure() {
        let mut plan = started(
            "name: x\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p}\n- {id: c, prompt: p, depends_on: [a, b]}\n",
        );
        for stage in ["a", "b"] {
            go(&mut plan, stage);
            fail(&mut plan, stage);
        }
        retry(&mut plan, "a", 10).unwrap();
        assert_eq!(status(&plan, "c"), StageStatus::Blocked);
        retry(&mut plan, "c", 10).unwrap();
        assert_eq!(status(&plan, "c"), StageStatus::Pending);
        assert_eq!(ready(&plan), ["a"], "it still needs them");
    }

    /// The scheduling of TestEngineCancelAndSwitchStage of the Go version.
    #[test]
    fn a_stage_can_be_stopped_alone() {
        let mut plan = started(CHAIN);
        go(&mut plan, "a");
        go(&mut plan, "other");
        assert_eq!(cancel(&mut plan, Some("a"), 6).unwrap(), ["a"]);
        assert_eq!(status(&plan, "a"), StageStatus::Running, "until it really stops");
        failed(&mut plan, "a", StageStatus::Cancelled, "", 7);
        assert_eq!((status(&plan, "a"), status(&plan, "b")), (StageStatus::Cancelled, StageStatus::Pending));
        assert_eq!(plan.stage("a").unwrap().error, None);
        assert_eq!((plan.status, ready(&plan)), (PlanStatus::Running, vec![]));
        assert_eq!(cancel(&mut plan, Some("b"), 6).unwrap(), [""; 0]);
        assert_eq!(status(&plan, "b"), StageStatus::Cancelled);
        fails(cancel(&mut plan, Some("b"), 6), "stage b is cancelled: there is nothing to stop");
        done(&mut plan, "other", 8);
        retry(&mut plan, "a", 9).unwrap();
        assert_eq!(ready(&plan), ["a"]);
    }

    #[test]
    fn a_stopped_plan_goes_on_where_it_was() {
        let mut plan = started(CHAIN);
        go(&mut plan, "other");
        fail(&mut plan, "other");
        go(&mut plan, "a");
        assert_eq!(cancel(&mut plan, None, 6).unwrap(), ["a"]);
        assert_eq!((plan.status, status(&plan, "c")), (PlanStatus::Stopped, StageStatus::Cancelled));
        fails(cancel(&mut plan, None, 6), "already stopped");
        fails(start(&mut plan, 6), "still stopping");
        failed(&mut plan, "a", StageStatus::Cancelled, "", 7);
        start(&mut plan, 8).unwrap();
        assert_eq!((plan.status, plan.started_at, plan.ended_at), (PlanStatus::Running, Some(1), None));
        assert_eq!((status(&plan, "c"), status(&plan, "other")), (StageStatus::Pending, StageStatus::Failed));
        assert_eq!(ready(&plan), ["a"]);
    }

    #[test]
    fn trying_a_stage_again_starts_a_stopped_plan() {
        let mut plan = started(CHAIN);
        cancel(&mut plan, None, 6).unwrap();
        retry(&mut plan, "a", 7).unwrap();
        assert_eq!((plan.status, ready(&plan)), (PlanStatus::Running, vec!["a".to_owned(), "other".into()]));
    }

    #[test]
    fn a_stage_that_finishes_while_the_plan_stops_is_done() {
        let mut plan = started("name: x\nstages:\n- {id: a, prompt: p}\n");
        go(&mut plan, "a");
        cancel(&mut plan, None, 6).unwrap();
        done(&mut plan, "a", 7);
        assert_eq!((plan.status, status(&plan, "a")), (PlanStatus::Stopped, StageStatus::Done));
        start(&mut plan, 8).unwrap();
        assert_eq!(plan.status, PlanStatus::Closing);
    }

    #[test]
    fn late_news_change_nothing() {
        let mut plan = started(CHAIN);
        let before = plan.clone();
        done(&mut plan, "a", 6);
        fail(&mut plan, "a");
        running(&mut plan, "a");
        done(&mut plan, "nope", 6);
        assert_eq!(plan, before);
        fails(cancel(&mut draft(CHAIN), None, 6), "has not started");
        fails(begin(&mut draft(CHAIN), "a", 6), "is not running");
    }
}
