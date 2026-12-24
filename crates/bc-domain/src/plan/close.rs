//! How the end of a plan goes: one step after another, and none after one that
//! failed.

use anyhow::{Result, bail, ensure};
use bc_proto::{FinishKind, FinishStep, Millis, Plan, PlanStatus, StepState};

/// The step to run now, or to go on with. None if there is nothing to do, or
/// not until the user tries again.
pub fn next_step(plan: &Plan) -> Option<FinishKind> {
    if plan.status != PlanStatus::Closing || plan.failed_step().is_some() {
        return None;
    }
    plan.finish.iter().find(|step| step.state != StepState::Done).map(|step| step.kind)
}

/// What became of a step. The plan is done after the last one.
pub fn step(plan: &mut Plan, kind: FinishKind, state: StepState, detail: Option<String>, now: Millis) {
    if plan.status != PlanStatus::Closing {
        return;
    }
    if let Some(step) = plan.finish.iter_mut().find(|step| step.kind == kind) {
        (step.state, step.detail) = (state, detail);
        step.failed_at = (state == StepState::Failed).then_some(now);
    }
    if plan.finish.iter().all(|step| step.state == StepState::Done) {
        plan.status = PlanStatus::Done;
        plan.ended_at = Some(now);
    }
}

/// The user's branches moved after the stages were put together: they have to
/// be again, on top of what there is now.
pub fn merge_again(plan: &mut Plan) {
    use FinishKind::{Integrate, Merge, Tests};
    for step in plan.finish.iter_mut().filter(|step| matches!(step.kind, Merge | Tests | Integrate)) {
        *step = FinishStep {
            kind: step.kind,
            state: StepState::Pending,
            detail: None,
            agent: None,
            failed_at: None,
        };
    }
    for repo in &mut plan.repos {
        (repo.result, repo.problem) = (None, None);
    }
}

/// The user tries again the step that failed.
pub fn retry_end(plan: &mut Plan) -> Result<()> {
    match plan.status {
        PlanStatus::Closing => {}
        PlanStatus::Done => bail!("\"{}\" is already done", plan.label()),
        _ => bail!("\"{}\" is not at its end: say which stage to try again", plan.label()),
    }
    ensure!(plan.failed_step().is_some(), "\"{}\" is still ending: nothing failed", plan.label());
    for step in plan.finish.iter_mut().filter(|step| step.state == StepState::Failed) {
        (step.state, step.detail, step.failed_at) = (StepState::Pending, None, None);
    }
    plan.repos.iter_mut().for_each(|repo| repo.problem = None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::testing::{fails, started};
    use super::super::{begin, done};
    use super::*;

    fn closing() -> Plan {
        let mut plan =
            started("name: p\nfinish: [commit, merge, tests, clean]\nstages: [{id: a, prompt: x}]");
        begin(&mut plan, "a", 1).unwrap();
        done(&mut plan, "a", 2);
        assert_eq!(plan.status, PlanStatus::Closing);
        plan
    }

    #[test]
    fn the_steps_run_in_order_until_the_plan_is_done() {
        let mut plan = closing();
        for kind in [FinishKind::Merge, FinishKind::Tests, FinishKind::Integrate, FinishKind::Clean] {
            assert_eq!(next_step(&plan), Some(kind));
            step(&mut plan, kind, StepState::Running, None, 3);
            assert_eq!(next_step(&plan), Some(kind), "after a restart it goes on with it");
            step(&mut plan, kind, StepState::Done, None, 4);
        }
        assert_eq!((next_step(&plan), plan.status, plan.ended_at), (None, PlanStatus::Done, Some(4)));
        fails(retry_end(&mut plan), "already done");
    }

    #[test]
    fn nothing_goes_on_after_a_failure_until_the_user_tries_again() {
        let mut plan = closing();
        fails(retry_end(&mut plan), "nothing failed");
        step(&mut plan, FinishKind::Merge, StepState::Failed, Some("why".into()), 3);
        assert_eq!(next_step(&plan), None);
        retry_end(&mut plan).unwrap();
        assert_eq!(next_step(&plan), Some(FinishKind::Merge));
        assert_eq!(plan.finish[0].detail, None);
    }

    #[test]
    fn it_is_merged_again_if_the_branches_moved() {
        let mut plan = closing();
        for kind in [FinishKind::Merge, FinishKind::Tests] {
            step(&mut plan, kind, StepState::Done, None, 3);
        }
        merge_again(&mut plan);
        assert_eq!(next_step(&plan), Some(FinishKind::Merge));
    }

    #[test]
    fn a_plan_that_runs_has_no_end_to_try_again() {
        let mut plan = started("name: p\nstages: [{id: a, prompt: x}]");
        fails(retry_end(&mut plan), "say which stage");
        assert_eq!(next_step(&plan), None);
    }
}
