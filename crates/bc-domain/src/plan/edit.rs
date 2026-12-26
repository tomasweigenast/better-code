//! What the user changes in a plan that was already submitted. The changes are
//! made in a copy: one that is not right changes nothing.

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{
    AgentChoice, Plan, PlanSettings, PlanSpec, PlanStatus, StageCriteria, StageKind, StageSpec, StageStatus,
    StageSwitch, StepKind,
};

use super::check::{check, clean};
use super::places::{Place, check_stage_places};
use super::run::{block_again, finish_steps, name};
use super::stage::agent_of;
use crate::config::clean_choice;

/// Replaces a stage that is neither running nor done. If it did not finish, it
/// is done with the new one when the user tries again.
pub fn edit_stage(plan: &mut Plan, stage: StageSpec, places: &[Place]) -> Result<()> {
    let id = stage.id.trim().to_owned();
    let status = status(plan, &id)?;
    ensure!(can_change(status), "stage {id} is {}: it cannot change", name(status));
    let mut spec = plan.spec.clone();
    *find(&mut spec, &id)? = stage;
    checked(&mut spec)?;
    check_stage_places(find(&mut spec, &id)?, places)?;
    plan.spec = spec;
    // It may depend on other ones now.
    block_again(plan, None);
    Ok(())
}

/// Replaces the criteria of stages that are neither running nor done. Stages
/// whose criteria stay the same may be running; all of the changes or none.
pub fn set_criteria(plan: &mut Plan, stages: Vec<StageCriteria>) -> Result<()> {
    check_open(plan)?;
    let mut spec = plan.spec.clone();
    for StageCriteria { stage, criteria } in stages {
        let id = stage.trim().to_owned();
        if find(&mut spec, &id)?.criteria == criteria {
            continue;
        }
        let status = status(plan, &id)?;
        ensure!(can_change(status), "stage {id} is {}: its criteria cannot change", name(status));
        find(&mut spec, &id)?.criteria = criteria;
    }
    checked(&mut spec)?;
    plan.spec = spec;
    Ok(())
}

/// Changes what is not of a stage, until they are all done.
pub fn edit_settings(plan: &mut Plan, settings: PlanSettings, places: &[Place]) -> Result<()> {
    check_open(plan)?;
    let PlanSettings { max_parallel, defaults, check_agents, conflict_agent, merge, finish } = settings;
    let mut spec =
        PlanSpec { max_parallel, defaults, check_agents, conflict_agent, merge, finish, ..plan.spec.clone() };
    // A stage that is running keeps the tests choice that its prompts were given.
    let (before, after) = (plan.spec.defaults.tests_by, spec.defaults.tests_by);
    if before.unwrap_or_default() != after.unwrap_or_default() {
        let running = spec.stages.iter_mut().filter(|stage| stage.options.tests_by.is_none());
        for stage in running.filter(|stage| plan.stage(&stage.id).is_some_and(|run| run.status.active())) {
            stage.options.tests_by = Some(before.unwrap_or_default());
        }
    }
    checked(&mut spec)?;
    for stage in spec.stages.iter().filter(|stage| changeable(plan, stage)) {
        check_stage_places(stage, places)?;
    }
    plan.finish = finish_steps(&spec);
    plan.spec = spec;
    Ok(())
}

/// Who runs the reviews or the tests of the plan. With `everywhere`, also the
/// ones for which the plan names somebody else, in the stages that are neither
/// running nor done.
pub fn set_check_agent(
    plan: &mut Plan,
    kind: StepKind,
    mut choice: AgentChoice,
    everywhere: bool,
) -> Result<()> {
    check_open(plan)?;
    clean_choice(&mut choice);
    let mut spec = plan.spec.clone();
    if everywhere {
        let stages = spec.stages.iter_mut().filter(|stage| changeable(plan, stage));
        let checks = stages.map(|stage| &mut stage.options.checks).chain([&mut spec.defaults.checks]);
        for step in checks.flatten().flatten().flatten() {
            if step.kind == kind && step.choice != AgentChoice::default() {
                step.choice = choice.clone();
            }
        }
    }
    match kind {
        StepKind::Review => spec.check_agents.review = choice,
        StepKind::Tests => spec.check_agents.tests = choice,
        StepKind::Custom => bail!("each custom check has its own agent"),
    }
    checked(&mut spec)?;
    plan.spec = spec;
    Ok(())
}

/// Gives a stage that is not done to another agent. If it is running, the
/// caller has to hand its work over. What is missing stays, but what the old
/// backend was told means nothing to another one.
pub fn switch_stage(plan: &mut Plan, stage: &str, to: &StageSwitch) -> Result<()> {
    ensure!(status(plan, stage)? != StageStatus::Done, "stage {stage} is already done");
    let mut spec = plan.spec.clone();
    let stage = find(&mut spec, stage)?;
    ensure!(stage.kind == StageKind::Task, "stage {} is a checkpoint: only its checks have agents", stage.id);
    let mut to = to.clone();
    clean_choice(&mut to.agent);
    let (_, before) = agent_of(&plan.spec, stage);
    let options = &mut stage.options;
    options.executor = to.executor.or(options.executor);
    options.agent.backend = to.agent.backend.or(options.agent.backend.take());
    let (_, after) = agent_of(&plan.spec, stage);
    let agent = &mut stage.options.agent;
    if after.backend != before.backend {
        (agent.model, agent.effort) = (None, None);
    }
    agent.model = to.agent.model.or(agent.model.take());
    agent.effort = to.agent.effort.or(agent.effort.take());
    checked(&mut spec)?;
    plan.spec = spec;
    Ok(())
}

fn checked(spec: &mut PlanSpec) -> Result<()> {
    clean(spec);
    check(spec)
}

fn find<'a>(spec: &'a mut PlanSpec, id: &str) -> Result<&'a mut StageSpec> {
    spec.stages.iter_mut().find(|stage| stage.id == id).with_context(|| format!("there is no stage \"{id}\""))
}

fn status(plan: &Plan, id: &str) -> Result<StageStatus> {
    let stage = plan.stage(id).with_context(|| format!("there is no stage \"{id}\""))?;
    Ok(stage.status)
}

fn can_change(status: StageStatus) -> bool {
    !status.active() && status != StageStatus::Done
}

fn changeable(plan: &Plan, stage: &StageSpec) -> bool {
    plan.stage(&stage.id).is_some_and(|stage| can_change(stage.status))
}

fn check_open(plan: &Plan) -> Result<()> {
    ensure!(
        !matches!(plan.status, PlanStatus::Closing | PlanStatus::Done),
        "the stages of \"{}\" are already done: it cannot change",
        plan.label()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use bc_proto::{Executor, FinishKind, OnDone, ProjectConfig};

    use super::super::testing::{draft, fails, places, started};
    use super::super::{StageRun, begin, failed, ready, resolve, running};
    use super::*;

    const TWO: &str = "name: ed\nstages:\n- {id: A, prompt: a}\n- {id: B, prompt: b, depends_on: [A]}\n";

    fn run(plan: &Plan, stage: &str) -> StageRun {
        resolve(&plan.spec, stage, &ProjectConfig::default(), &places()).unwrap()
    }

    fn choice(backend: &str, model: &str, effort: &str) -> AgentChoice {
        let text = |text: &str| Some(text.to_owned()).filter(|text| !text.is_empty());
        AgentChoice { backend: text(backend), model: text(model), effort: text(effort) }
    }

    fn set(plan: &mut Plan, stage: &str, status: StageStatus) {
        plan.stage_mut(stage).unwrap().status = status;
    }

    /// The edits of a stage . A
    /// setting of the plan cannot be given to a stage here, and neither can an
    /// executor that does not exist.
    #[test]
    fn a_stage_can_change_until_it_runs() {
        let mut plan = draft(TWO);
        let places = places();
        let mut stage = plan.spec.stages[1].clone();
        stage.options.executor = Some(Executor::Headless);
        stage.options.agent = choice("opencode", "", " high ");
        stage.prompt = " new prompt ".into();
        edit_stage(&mut plan, stage.clone(), &places).unwrap();
        let b = run(&plan, "B");
        assert_eq!(
            (b.executor, b.agent, b.prompt.as_str()),
            (Executor::Headless, choice("opencode", "", "high"), "new prompt")
        );

        let before = plan.clone();
        for (change, why) in [
            (StageSpec { prompt: " ".into(), ..stage.clone() }, "it needs a prompt"),
            (StageSpec { id: "C".into(), ..stage.clone() }, "there is no stage \"C\""),
            (
                StageSpec { depends_on: vec!["C".into()], ..stage.clone() },
                "there is no stage \"C\" to depend on",
            ),
            (StageSpec { folders: vec!["docs".into()], ..stage.clone() }, "has no git repository"),
            (
                StageSpec {
                    options: before.spec.defaults.clone(),
                    kind: StageKind::Checkpoint,
                    depends_on: vec![],
                    ..stage.clone()
                },
                "a checkpoint needs depends_on",
            ),
        ] {
            fails(edit_stage(&mut plan, change, &places), why);
            assert_eq!(plan, before, "{why}");
        }
        let a = plan.spec.stages[0].clone();
        for (status, why) in [(StageStatus::Done, "A is done"), (StageStatus::Preparing, "A is running")] {
            set(&mut plan, "A", status);
            fails(edit_stage(&mut plan, a.clone(), &places), why);
        }
        set(&mut plan, "A", StageStatus::Failed);
        edit_stage(&mut plan, a, &places).unwrap();
    }

    #[test]
    fn a_stage_can_depend_on_others_after_a_change() {
        let mut plan = started(TWO);
        begin(&mut plan, "A", 2).unwrap();
        failed(&mut plan, "A", StageStatus::Failed, "boom", 3);
        let mut stage = plan.spec.stages[1].clone();
        stage.depends_on.clear();
        edit_stage(&mut plan, stage, &places()).unwrap();
        assert_eq!(ready(&plan), ["B"]);
        let cycle = StageSpec { depends_on: vec!["B".into()], ..plan.spec.stages[0].clone() };
        edit_stage(&mut plan, cycle, &places()).unwrap();
        let cycle = StageSpec { depends_on: vec!["A".into()], ..plan.spec.stages[1].clone() };
        fails(edit_stage(&mut plan, cycle, &places()), "dependency cycle");
    }

    /// The edits of the plan .
    #[test]
    fn the_settings_reach_the_stages_and_the_end() {
        let mut plan = draft(TWO);
        let places = places();
        let mut settings = PlanSettings::from(&plan.spec);
        settings.defaults.on_done = Some(OnDone::Ask);
        settings.max_parallel = 4;
        settings.finish = vec![FinishKind::Pr, FinishKind::Commit, FinishKind::Merge];
        edit_settings(&mut plan, settings.clone(), &places).unwrap();
        assert_eq!((run(&plan, "B").on_done, plan.spec.max_parallel), (OnDone::Ask, 4));
        use FinishKind::*;
        assert_eq!(
            plan.finish.iter().map(|step| step.kind).collect::<Vec<_>>(),
            [Merge, Integrate, Push, Pr]
        );

        let before = plan.clone();
        let zero = PlanSettings { max_parallel: 0, ..settings.clone() };
        fails(edit_settings(&mut plan, zero, &places), "at least one stage");
        // B would not see the work of A.
        let alone = PlanSettings { finish: vec![Tests], ..settings.clone() };
        fails(edit_settings(&mut plan, alone, &places), "without commit, stage B cannot depend on others");
        assert_eq!(plan, before);
        plan.status = PlanStatus::Closing;
        fails(edit_settings(&mut plan, settings, &places), "already done");
    }

    #[test]
    fn more_stages_can_run_at_once_in_a_running_plan() {
        let mut plan = started(
            "name: mp\nmax_parallel: 1\nstages:\n- {id: A, prompt: a}\n- {id: B, prompt: b}\n- {id: C, prompt: c}\n",
        );
        begin(&mut plan, "A", 2).unwrap();
        assert_eq!(ready(&plan), [""; 0]);
        let settings = PlanSettings { max_parallel: 3, ..PlanSettings::from(&plan.spec) };
        edit_settings(&mut plan, settings, &places()).unwrap();
        assert_eq!(ready(&plan), ["B", "C"]);
    }

    /// Here the choice comes whole, so
    /// there is no "keep the effort", nor backends that have to be the same
    #[test]
    fn another_agent_for_the_checks() {
        let explicit = "checks: [[{name: security, kind: review, backend: claude, model: opus, effort: high}, {name: tests, model: haiku}]]";
        let mut plan = draft(&format!(
            "name: plan\nstages:\n- {{id: implicit, prompt: p}}\n- {{id: explicit, prompt: p, {explicit}}}\n- {{id: running, prompt: p, {explicit}}}\n"
        ));
        set(&mut plan, "running", StageStatus::Running);
        let model = |plan: &Plan, stage: &str| run(plan, stage).checks[0][0].choice.model.clone();
        let sonnet = choice("claude", "sonnet", "high");
        set_check_agent(&mut plan, StepKind::Review, sonnet.clone(), false).unwrap();
        assert_eq!(model(&plan, "implicit").as_deref(), Some("sonnet"));
        assert_eq!(model(&plan, "explicit").as_deref(), Some("opus"));

        set_check_agent(&mut plan, StepKind::Review, sonnet.clone(), true).unwrap();
        let checks = run(&plan, "explicit").checks;
        assert_eq!((checks.len(), checks[0].len(), checks[0][0].name.as_str()), (1, 2, "security"));
        assert_eq!((&checks[0][0].choice, checks[0][1].choice.model.as_deref()), (&sonnet, Some("haiku")));
        assert_eq!(model(&plan, "running").as_deref(), Some("opus"));
        assert_eq!(plan.spec.stages[0].options.checks, None, "it still follows the defaults");

        let before = plan.clone();
        fails(set_check_agent(&mut plan, StepKind::Custom, sonnet, false), "has its own agent");
        assert_eq!(plan, before);
    }

    /// without
    /// the policy: a check that stops naming somebody follows the plan again.
    #[test]
    fn a_check_can_go_back_to_the_agent_of_the_plan() {
        let mut plan = draft(
            "name: plan\ndefaults: {checks: [{name: tests, model: haiku}]}\nstages:\n- {id: A, prompt: p, checks: [{name: tests, model: opus}]}\n- {id: B, prompt: p}\n",
        );
        set_check_agent(&mut plan, StepKind::Tests, choice(" ", "", ""), true).unwrap();
        set_check_agent(&mut plan, StepKind::Tests, choice("codex", "", ""), false).unwrap();
        for stage in ["A", "B"] {
            assert_eq!(run(&plan, stage).checks[0][0].choice, choice("codex", "", ""), "{stage}");
        }
    }

    #[test]
    fn another_agent_for_a_stage() {
        let mut plan = started("name: s\nstages:\n- {id: A, prompt: p, model: sonnet, effort: low}\n");
        begin(&mut plan, "A", 2).unwrap();
        running(&mut plan, "A");
        let to = |executor, agent| StageSwitch { executor, agent };
        switch_stage(&mut plan, "A", &to(None, choice("", "opus", ""))).unwrap();
        assert_eq!(run(&plan, "A").agent, choice("claude", "opus", "low"));
        assert_eq!(plan.stages[0].status, StageStatus::Running, "only the spec changes");

        let before = plan.clone();
        fails(
            switch_stage(&mut plan, "A", &to(None, choice("other", "", ""))),
            "needs \"executor: headless\"",
        );
        assert_eq!(plan, before);
        switch_stage(&mut plan, "A", &to(Some(Executor::Headless), choice("other", "", ""))).unwrap();
        let a = run(&plan, "A");
        assert_eq!((a.executor, a.agent), (Executor::Headless, choice("other", "", "")));
        // The same backend keeps the rest.
        switch_stage(&mut plan, "A", &to(None, choice("other", "m", "max"))).unwrap();
        switch_stage(&mut plan, "A", &to(None, choice("other", "", ""))).unwrap();
        assert_eq!(run(&plan, "A").agent, choice("other", "m", "max"));
        set(&mut plan, "A", StageStatus::Done);
        fails(switch_stage(&mut plan, "A", &to(None, choice("claude", "", ""))), "already done");
        fails(switch_stage(&mut plan, "Z", &to(None, choice("", "", ""))), "there is no stage \"Z\"");
    }

    #[test]
    fn a_session_does_not_get_the_model_of_the_default_backend() {
        let mut plan = draft(
            "name: s\ndefaults: {executor: headless, backend: codex}\nstages:\n- {id: A, prompt: p, model: gpt}\n\
             - {id: g, kind: checkpoint, depends_on: [A]}\n",
        );
        let session = StageSwitch { executor: Some(Executor::Session), agent: AgentChoice::default() };
        switch_stage(&mut plan, "A", &session).unwrap();
        assert_eq!(run(&plan, "A").agent, choice("claude", "", ""));
        fails(switch_stage(&mut plan, "g", &session), "is a checkpoint");
    }
}
