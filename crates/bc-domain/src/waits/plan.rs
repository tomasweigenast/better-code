//! What a plan waits for, and how it is said.

use std::hash::{DefaultHasher, Hash, Hasher};

use bc_proto::{FinishKind, Millis, Plan, PlanRef, PlanStage, PlanStatus, Snapshot, StageStatus};

use super::first_line;
use super::flow::count;

/// What a stage is called.
pub fn title<'a>(plan: &'a Plan, stage: &'a str) -> &'a str {
    match plan.spec.stage(stage) {
        Some(spec) if !spec.title.is_empty() => &spec.title,
        _ => stage,
    }
}

/// What some work of a plan is called.
pub fn work_title(snapshot: &Snapshot, work: &PlanRef) -> String {
    match (snapshot.plan(&work.plan), work.stage.as_deref()) {
        (Some(plan), Some(stage)) => title(plan, stage).to_owned(),
        (Some(plan), None) => format!("The end of {}", plan.label()),
        (None, stage) => stage.unwrap_or(&work.plan).to_owned(),
    }
}

/// The stages that need to be tried again.
pub fn broken(plan: &Plan) -> impl Iterator<Item = &PlanStage> {
    let broken = |stage: &&PlanStage| matches!(stage.status, StageStatus::Failed | StageStatus::Interrupted);
    plan.stages.iter().filter(move |stage| plan.status == PlanStatus::Running && broken(stage))
}

/// Since when the plan itself waits for the user. What its agents and its
/// sessions wait for is known by itself.
pub fn waits_since(plan: &Plan) -> Option<Millis> {
    let ended = |stage: &PlanStage| stage.ended_at.unwrap_or(plan.created_at);
    match plan.status {
        PlanStatus::Draft => Some(plan.created_at),
        PlanStatus::Running => broken(plan).map(ended).max(),
        PlanStatus::Closing => {
            let failed = plan.failed_step()?.failed_at;
            failed.or_else(|| plan.stages.iter().map(ended).max())
        }
        PlanStatus::Stopped | PlanStatus::Done => None,
    }
}

/// What the user sees of a plan that waits, as a number: a decision names it,
/// so that it is never about a plan that was changed, or that failed again.
pub fn mark(plan: &Plan) -> u64 {
    let mut hasher = DefaultHasher::new();
    (plan.created_at, plan.status as u8).hash(&mut hasher);
    match plan.status {
        PlanStatus::Draft => {
            serde_json::to_string(&plan.spec).unwrap_or_default().hash(&mut hasher);
        }
        PlanStatus::Running => {
            for stage in broken(plan) {
                (&stage.id, stage.attempt, stage.ended_at).hash(&mut hasher);
            }
        }
        _ => {
            if let Some(step) = plan.failed_step() {
                (step.kind as u8, step.failed_at).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

/// What the plan itself needs from the user.
pub fn wait_message(plan: &Plan) -> String {
    if plan.status == PlanStatus::Draft {
        return format!("It is ready to start, with {}.", count(plan.stages.len(), "stage"));
    }
    if let Some(step) = plan.failed_step() {
        let why = step.detail.as_deref().map(str::trim).filter(|why| !why.is_empty());
        let name = step_name(step.kind);
        return why
            .map_or_else(|| format!("Failed: {}", name.to_lowercase()), |why| format!("{name}: {why}"));
    }
    let broken: Vec<_> = broken(plan).collect();
    let one = |stage: &PlanStage| {
        let how = if stage.status == StageStatus::Failed { "failed" } else { "was interrupted" };
        let name = title(plan, &stage.id);
        match stage.error.as_deref().map(first_line).filter(|why| !why.is_empty()) {
            Some(why) => format!("“{name}” {how}: {why}"),
            None => format!("“{name}” {how}"),
        }
    };
    broken.iter().map(|stage| one(stage)).collect::<Vec<_>>().join("\n")
}

/// What a step of the end does.
pub fn step_name(kind: FinishKind) -> &'static str {
    match kind {
        FinishKind::Commit => "Commit each stage",
        FinishKind::Merge => "Merge the stages",
        FinishKind::Tests => "Test it all together",
        FinishKind::Integrate => "Move the branches",
        FinishKind::Push => "Push",
        FinishKind::Pr => "Open the pull requests",
        FinishKind::Clean => "Clean up",
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::{FinishStep, StepState};

    use super::*;

    fn closing(failed_at: Millis) -> Plan {
        let finish = vec![FinishStep {
            kind: FinishKind::Push,
            state: StepState::Failed,
            detail: Some("no network".into()),
            agent: None,
            failed_at: Some(failed_at),
        }];
        Plan { status: PlanStatus::Closing, finish, ..draft() }
    }

    fn draft() -> Plan {
        serde_json::from_value(serde_json::json!({
            "id": "login", "project": 1, "status": "draft", "stages": [], "repos": [], "finish": [],
            "created_at": 5, "started_at": null, "ended_at": null,
            "spec": { "name": "login", "max_parallel": 2, "stages": [], "finish": [] },
        }))
        .unwrap()
    }

    #[test]
    fn a_draft_that_was_edited_has_another_mark() {
        let (plan, mut edited) = (draft(), draft());
        assert_eq!(mark(&plan), mark(&edited));
        edited.spec.max_parallel = 3;
        assert_ne!(mark(&plan), mark(&edited));
    }

    #[test]
    fn the_same_failure_later_is_another_wait() {
        let (first, second) = (closing(10), closing(20));
        assert_ne!(mark(&first), mark(&second));
        assert_eq!((waits_since(&first), waits_since(&second)), (Some(10), Some(20)));
    }
}
