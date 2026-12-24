//! What a plan waits for, and how it is said.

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
            plan.failed_step()?;
            plan.stages.iter().map(ended).max()
        }
        PlanStatus::Stopped | PlanStatus::Done => None,
    }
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
