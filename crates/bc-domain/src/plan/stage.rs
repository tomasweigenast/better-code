//! How a stage is done, once the plan, its defaults and the project have been
//! heard.

use bc_proto::{
    AgentChoice, CheckAgents, CommitSpec, Executor, FinishKind, OnDone, Plan, PlanSpec, ProjectConfig,
    StageId, StageKind, StageSpec, Step, StepKind, TestsBy,
};

use super::places::{Place, primary, same};

/// Lets Claude approve what is safe: nobody looks at the prompts of a stage.
const PERMISSION_MODE: &str = "auto";

/// A stage with everything decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageRun {
    pub id: StageId,
    pub title: String,
    pub kind: StageKind,
    pub prompt: String,
    /// The aliases as the project has them. Never empty for a task.
    pub folders: Vec<String>,
    pub commit: CommitSpec,
    pub executor: Executor,
    /// Always with a backend.
    pub agent: AgentChoice,
    pub checks: Vec<Vec<Step>>,
    pub on_done: OnDone,
    pub max_rounds: u32,
    pub permission_mode: String,
    pub compact_above: Option<u8>,
    pub tests_by: TestsBy,
}

/// None if there is no such stage.
pub fn resolve(spec: &PlanSpec, stage: &str, project: &ProjectConfig, places: &[Place]) -> Option<StageRun> {
    let stage = spec.stage(stage)?;
    let StageSpec { id, title, kind, prompt, commit, options, .. } = stage;
    let defaults = &spec.defaults;
    let (executor, agent) = agent_of(spec, stage);
    let mut checks = options.checks.as_ref().or(defaults.checks.as_ref()).unwrap_or(&project.checks).clone();
    for step in checks.iter_mut().flatten() {
        if step.choice == AgentChoice::default() {
            step.choice = check_agent(&spec.check_agents, step.kind).cloned().unwrap_or_default();
        }
    }
    let max_rounds = options.max_rounds.or(defaults.max_rounds).unwrap_or(project.max_rounds);
    let mode = options.permission_mode.as_deref().or(defaults.permission_mode.as_deref());
    Some(StageRun {
        id: id.clone(),
        title: title.clone(),
        kind: *kind,
        prompt: prompt.clone(),
        folders: aliases(stage, places),
        commit: commit.clone(),
        executor,
        agent,
        checks,
        on_done: on_done_of(spec, stage),
        // Nobody would correct what the checks of a checkpoint find.
        max_rounds: if *kind == StageKind::Checkpoint { 0 } else { max_rounds },
        permission_mode: mode.unwrap_or(PERMISSION_MODE).to_owned(),
        compact_above: options.compact_above.or(defaults.compact_above).or(project.compact_above),
        tests_by: options.tests_by.or(defaults.tests_by).unwrap_or_default(),
    })
}

/// What the checks of a stage lead to: its own choice, else the plan's default.
pub fn on_done_of(spec: &PlanSpec, stage: &StageSpec) -> OnDone {
    stage.options.on_done.or(spec.defaults.on_done).unwrap_or_default()
}

/// [`resolve`] for a stage of a plan that may have begun: what its checks lead
/// to is what it began with.
pub fn run_of(plan: &Plan, stage: &str, project: &ProjectConfig, places: &[Place]) -> Option<StageRun> {
    let mut run = resolve(&plan.spec, stage, project, places)?;
    if let Some(on_done) = plan.stage(stage)?.on_done {
        run.on_done = on_done;
    }
    Some(run)
}

impl StageRun {
    /// What the workflow of the stage follows, instead of the config of the
    /// project.
    pub fn config(&self, spec: &PlanSpec, project: &ProjectConfig) -> ProjectConfig {
        ProjectConfig {
            checks: self.checks.clone(),
            max_rounds: self.max_rounds,
            auto_approve: self.on_done == OnDone::Auto,
            commit: spec.has(FinishKind::Commit),
            clear: false,
            next: false,
            compact_above: self.compact_above,
            ..project.clone()
        }
    }
}

fn aliases(stage: &StageSpec, places: &[Place]) -> Vec<String> {
    if stage.folders.is_empty() && stage.kind == StageKind::Task {
        return primary(places).map(|place| place.alias.clone()).into_iter().collect();
    }
    let known =
        |alias: &String| places.iter().find(|place| same(&place.alias, alias)).map(|place| &place.alias);
    stage.folders.iter().map(|alias| known(alias).unwrap_or(alias).clone()).collect()
}

/// Who does a stage, always with a backend.
pub(super) fn agent_of(spec: &PlanSpec, stage: &StageSpec) -> (Executor, AgentChoice) {
    let (own, defaults) = (&stage.options, &spec.defaults);
    let executor = own.executor.or(defaults.executor).unwrap_or_default();
    // A session is always Claude, so the default backend is for the others.
    let default = defaults.agent.backend.as_deref().unwrap_or("claude");
    let fallback = if executor == Executor::Session { "claude" } else { default };
    let backend = own.agent.backend.as_deref().unwrap_or(fallback);
    let mut agent = AgentChoice { backend: Some(backend.to_owned()), ..own.agent.clone() };
    // A model means nothing to another backend.
    if backend == default {
        agent.model = agent.model.or_else(|| defaults.agent.model.clone());
        agent.effort = agent.effort.or_else(|| defaults.agent.effort.clone());
    }
    (executor, agent)
}

fn check_agent(agents: &CheckAgents, kind: StepKind) -> Option<&AgentChoice> {
    match kind {
        StepKind::Review => Some(&agents.review),
        StepKind::Tests => Some(&agents.tests),
        StepKind::Custom => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::testing::{places, spec};
    use super::super::{merge_order, parse, waves};
    use super::*;

    const SAMPLE: &str = "
name: m9
max_parallel: 2
defaults: { executor: headless, backend: opencode, checks: [review] }
check_agents: { review: { backend: claude, model: sonnet } }
stages:
  - id: M9.1
    title: base
    prompt_file: m91.md
    executor: session
    model: opus
  - id: M9.2
    prompt: do two
    depends_on: [M9.1]
  - id: M9.3
    prompt: do three
    depends_on: [M9.1]
    checks: []
  - id: gate
    kind: checkpoint
    depends_on: [M9.2, M9.3]
    checks: [review, tests]
merge: { order: [M9.1, M9.3] }
";

    fn run(spec: &PlanSpec, stage: &str) -> StageRun {
        resolve(spec, stage, &ProjectConfig::default(), &places()).unwrap()
    }

    fn agent(run: &StageRun) -> (&str, Option<&str>) {
        (run.agent.backend.as_deref().unwrap(), run.agent.model.as_deref())
    }

    fn names(run: &StageRun) -> Vec<&str> {
        run.checks.iter().flatten().map(|step| step.name.as_str()).collect()
    }

    /// without its table.
    #[test]
    fn stages_follow_the_defaults() {
        let files = BTreeMap::from([("m91.md".to_owned(), "the base".to_owned())]);
        let mut spec = parse(SAMPLE, &files).unwrap();
        let one = run(&spec, "M9.1");
        assert_eq!((one.prompt.as_str(), one.executor), ("the base", Executor::Session));
        assert_eq!(agent(&one), ("claude", Some("opus")));
        let two = run(&spec, "M9.2");
        assert_eq!((two.executor, agent(&two)), (Executor::Headless, ("opencode", None)));
        assert_eq!((names(&two), two.on_done, two.max_rounds), (vec!["review"], OnDone::Auto, 2));

        spec.defaults.agent.model = Some("sonnet".into());
        assert_eq!(agent(&run(&spec, "M9.2")), ("opencode", Some("sonnet")));
        assert_eq!(agent(&run(&spec, "M9.1")), ("claude", Some("opus")));
        spec.defaults.agent.backend = None;
        assert_eq!(agent(&run(&spec, "M9.2")), ("claude", Some("sonnet")));
        // A model of Claude is not for another backend.
        spec.stages[2].options.agent.backend = Some("cmd".into());
        assert_eq!(agent(&run(&spec, "M9.3")), ("cmd", None));
        spec.stages[2].options.agent.backend = None;
        spec.defaults.agent.backend = Some("opencode".into());
        assert_eq!(names(&run(&spec, "M9.3")), [""; 0]);

        assert_eq!(waves(&spec).unwrap(), [vec!["M9.1"], vec!["M9.2", "M9.3"], vec!["gate"]]);
        assert_eq!(merge_order(&spec), ["M9.1", "M9.3", "M9.2", "gate"]);
        assert_eq!(resolve(&spec, "nope", &ProjectConfig::default(), &places()), None);
    }

    #[test]
    fn checks_come_from_the_stage_the_defaults_or_the_project() {
        let mut spec = spec(
            "name: p\ncheck_agents:\n  review: {model: opus}\ndefaults:\n  steps:\n    - [review, {name: docs, prompt: read them}]\n    - tests\n\
             stages:\n- {id: a, prompt: x}\n- {id: b, prompt: y, checks: [tests]}\n- {id: c, prompt: z, steps: []}\n",
        );
        let a = run(&spec, "a");
        assert_eq!((names(&a), a.checks.len()), (vec!["review", "docs", "tests"], 2));
        assert_eq!(a.checks[0][0].choice.model.as_deref(), Some("opus"));
        assert_eq!(
            (a.checks[0][1].kind, &a.checks[0][1].choice),
            (StepKind::Custom, &AgentChoice::default())
        );
        assert_eq!(names(&run(&spec, "b")), ["tests"]);
        assert_eq!(names(&run(&spec, "c")), [""; 0]);
        spec.defaults.checks = None;
        let project = ProjectConfig { checks: vec![vec![Step::new(StepKind::Review)]], ..Default::default() };
        let a = resolve(&spec, "a", &project, &places()).unwrap();
        assert_eq!((names(&a), a.checks[0][0].choice.model.as_deref()), (vec!["review"], Some("opus")));
    }

    /// without the policy,
    /// what is left is that a check with an agent of its own keeps it whole.
    #[test]
    fn a_check_with_an_agent_keeps_it() {
        let spec = spec(
            "name: acp\ncheck_agents: {tests: {backend: cmd-acp, model: deepseek}}\nstages:\n\
             - {id: a, prompt: a, checks: [tests]}\n\
             - {id: b, prompt: b, checks: [{name: tests}]}\n\
             - {id: c, prompt: c, checks: [{name: tests, backend: cmd-acp, effort: high}]}\n",
        );
        let choice = |stage| run(&spec, stage).checks[0][0].choice.clone();
        for stage in ["a", "b"] {
            assert_eq!(choice(stage), spec.check_agents.tests, "{stage}");
        }
        let own = AgentChoice { backend: Some("cmd-acp".into()), model: None, effort: Some("high".into()) };
        assert_eq!(choice("c"), own);
    }

    /// There, "after the steps" is 0 here.
    #[test]
    fn when_a_session_is_compacted() {
        let mut spec = spec(
            "name: c\ndefaults: {compact_above: 70}\nstages:\n- {id: a, prompt: x}\n- {id: b, prompt: y, compact_above: 0}\n",
        );
        assert_eq!(run(&spec, "a").compact_above, Some(70));
        assert_eq!(run(&spec, "b").compact_above, Some(0));
        spec.defaults.compact_above = None;
        assert_eq!(run(&spec, "a").compact_above, ProjectConfig::default().compact_above);
        spec.defaults.compact_above = Some(120);
        assert!(super::super::check(&spec).is_err());
    }

    /// The prompts belong to `bc-agents`.
    #[test]
    fn who_writes_the_tests() {
        let mut spec = spec(
            "name: t\nstages:\n- {id: a, prompt: x, checks: [review, tests]}\n\
             - {id: b, prompt: y, checks: [tests], tests_by: implementer}\n",
        );
        assert_eq!(run(&spec, "a").tests_by, TestsBy::Check);
        assert_eq!(run(&spec, "b").tests_by, TestsBy::Implementer);
        spec.defaults.tests_by = Some(TestsBy::Implementer);
        assert_eq!(run(&spec, "a").tests_by, TestsBy::Implementer);
    }

    #[test]
    fn a_stage_knows_its_folders() {
        let mut spec =
            spec("name: x\nstages:\n- {id: a, prompt: p}\n- {id: g, kind: checkpoint, depends_on: [a]}\n");
        assert_eq!(run(&spec, "a").folders, ["api"]);
        assert_eq!(run(&spec, "g").folders, [""; 0]);
        spec.stages[0].folders = vec!["WEB".into()];
        assert_eq!(run(&spec, "a").folders, ["web"]);
    }

    #[test]
    fn the_workflow_of_a_stage() {
        let mut spec = spec(
            "name: x\nstages:\n- {id: a, prompt: p, on_done: ask, max_rounds: 5, compact_above: 9, checks: [tests]}\n\
             - {id: g, kind: checkpoint, depends_on: [a], max_rounds: 5}\n",
        );
        let project =
            ProjectConfig { guard: false, read_guard: None, auto_approve: true, ..Default::default() };
        let config = |spec: &PlanSpec, stage| {
            resolve(spec, stage, &project, &places()).unwrap().config(spec, &project)
        };
        assert_eq!(
            config(&spec, "a"),
            ProjectConfig {
                checks: vec![vec![Step::new(StepKind::Tests)]],
                max_rounds: 5,
                auto_approve: false,
                commit: true,
                clear: false,
                next: false,
                compact_above: Some(9),
                ..project.clone()
            }
        );
        let gate = config(&spec, "g");
        assert_eq!((gate.max_rounds, gate.auto_approve, gate.checks), (0, true, project.checks.clone()));
        assert_eq!(run(&spec, "a").permission_mode, "auto");
        spec.finish = vec![];
        assert!(!config(&spec, "a").commit);
    }
}
