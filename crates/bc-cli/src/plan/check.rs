//! How a plan would run.

use anyhow::Result;
use bc_proto::{AgentChoice, Executor, OnDone, PlanCheck, PlanSpec, Project, StageKind, StageSpec, Step};

use super::report::finish_name;
use crate::output::{Cell, print_table, print_text};

pub fn show(check: &PlanCheck, project: &Project) -> Result<()> {
    let head = ["STAGE", "WAVE", "DEPENDS", "FOLDERS", "WHO", "CHECKS", "ON DONE", "TITLE"];
    print_table(head, rows(check, project))?;
    print_text(&format!("\n{}", summary(check)))
}

fn rows(check: &PlanCheck, project: &Project) -> Vec<[Cell; 8]> {
    let spec = &check.spec;
    let waves = check.waves.iter().zip(1..);
    let stages = waves.flat_map(|(wave, number)| wave.iter().map(move |id| (id, number)));
    let row = |(id, wave): (&String, usize)| {
        let stage = spec.stage(id)?;
        Some([
            (&**id).into(),
            wave.to_string().into(),
            or_dash(stage.depends_on.join(", ")),
            folders(stage, project),
            who(spec, stage).into(),
            checks(spec, stage, project),
            on_done(spec, stage).into(),
            (&*stage.title).into(),
        ])
    };
    stages.filter_map(row).collect()
}

fn or_dash(text: String) -> Cell {
    if text.is_empty() { "-".into() } else { text.into() }
}

fn folders(stage: &StageSpec, project: &Project) -> Cell {
    if stage.kind == StageKind::Checkpoint || !stage.folders.is_empty() {
        return or_dash(stage.folders.join(", "));
    }
    or_dash(project.primary().map(|folder| folder.alias.clone()).unwrap_or_default())
}

fn who(spec: &PlanSpec, stage: &StageSpec) -> String {
    const CLAUDE: &str = "claude";
    if stage.kind == StageKind::Checkpoint {
        return "checkpoint".into();
    }
    let (own, usual) = (&stage.options.agent, &spec.defaults.agent);
    let usual_backend = usual.backend.as_deref().unwrap_or(CLAUDE);
    let (executor, backend) = match stage.options.executor.or(spec.defaults.executor).unwrap_or_default() {
        Executor::Session => ("session", CLAUDE),
        Executor::Headless => ("headless", usual_backend),
    };
    let backend = own.backend.as_deref().unwrap_or(backend);
    // The model of a backend means nothing to another one.
    let usual = (backend == usual_backend).then_some(usual);
    let choice = AgentChoice {
        backend: Some(backend.into()),
        model: own.model.clone().or_else(|| usual?.model.clone()),
        effort: own.effort.clone().or_else(|| usual?.effort.clone()),
    };
    format!("{executor} {}", agent(&choice))
}

fn agent(choice: &AgentChoice) -> String {
    let mut out = choice.backend.clone().unwrap_or_else(|| "claude".into());
    if let Some(model) = &choice.model {
        out.push_str(&format!("/{model}"));
    }
    if let Some(effort) = &choice.effort {
        out.push_str(&format!(" {effort}"));
    }
    out
}

/// Groups in the order in which they run.
fn checks(spec: &PlanSpec, stage: &StageSpec, project: &Project) -> Cell {
    let groups =
        stage.options.checks.as_ref().or(spec.defaults.checks.as_ref()).unwrap_or(&project.config.checks);
    let group = |steps: &Vec<Step>| steps.iter().map(|step| &*step.name).collect::<Vec<_>>().join("+");
    or_dash(groups.iter().map(group).collect::<Vec<_>>().join(" → "))
}

fn on_done(spec: &PlanSpec, stage: &StageSpec) -> &'static str {
    match stage.options.on_done.or(spec.defaults.on_done).unwrap_or_default() {
        OnDone::Auto => "auto",
        OnDone::Ask => "ask",
    }
}

fn summary(check: &PlanCheck) -> String {
    let spec = &check.spec;
    let mut out = String::new();
    for (wave, number) in check.waves.iter().zip(1..) {
        out.push_str(&format!("Wave {number}: {}\n", wave.join(", ")));
    }
    out.push_str(&format!("At the same time: up to {}\n", spec.max_parallel));
    out.push_str(&format!("Merge order: {}\n", check.order.join(" → ")));
    let steps: Vec<_> = spec.finish.iter().map(|kind| finish_name(*kind)).collect();
    out.push_str(&format!(
        "At the end: {}\n",
        if steps.is_empty() { "nothing".into() } else { steps.join(" → ") }
    ));
    let others = [
        ("Reviews", &spec.check_agents.review),
        ("Tests", &spec.check_agents.tests),
        ("Conflicts", &spec.conflict_agent),
    ];
    for (what, choice) in others.into_iter().filter(|(_, choice)| **choice != AgentChoice::default()) {
        out.push_str(&format!("{what}: {}\n", agent(choice)));
    }
    let with: Vec<_> = spec.stages.iter().filter(|stage| !stage.criteria.is_empty()).collect();
    if !with.is_empty() {
        out.push_str("\nCriteria: each one has to be met when the stage is done\n");
        for stage in with {
            out.push_str(&format!("{}\n", stage.id));
            for (number, text) in stage.criteria.iter().enumerate() {
                out.push_str(&format!("  {}. {text}\n", number + 1));
            }
        }
    }
    if !check.notices.is_empty() {
        out.push_str("\nTake into account:\n");
        check.notices.iter().for_each(|notice| out.push_str(&format!("- {notice}\n")));
    }
    out
}

#[cfg(test)]
mod tests {
    use bc_proto::StageOptions;

    use super::super::report::tests::plan;
    use super::*;

    fn choice(backend: Option<&str>, model: Option<&str>) -> AgentChoice {
        AgentChoice { backend: backend.map(Into::into), model: model.map(Into::into), effort: None }
    }

    #[test]
    fn a_model_is_only_for_its_backend() {
        let who = |defaults: AgentChoice, executor, own: AgentChoice| {
            let mut spec = plan("m9", &["api"]).spec;
            spec.defaults = StageOptions { agent: defaults, executor: Some(executor), ..Default::default() };
            spec.stages[0].options.agent = own;
            super::who(&spec, &spec.stages[0])
        };
        let codex = || choice(Some("codex"), Some("gpt"));
        assert_eq!(who(codex(), Executor::Headless, choice(None, None)), "headless codex/gpt");
        assert_eq!(who(codex(), Executor::Session, choice(None, None)), "session claude");
        assert_eq!(who(codex(), Executor::Session, choice(None, Some("opus"))), "session claude/opus");
        let sonnet = || choice(None, Some("sonnet"));
        assert_eq!(who(sonnet(), Executor::Session, choice(None, None)), "session claude/sonnet");
        assert_eq!(who(sonnet(), Executor::Headless, choice(Some("codex"), None)), "headless codex");
    }
}
