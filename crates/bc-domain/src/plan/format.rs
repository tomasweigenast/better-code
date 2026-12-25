//! The text of a `plan.yml`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bc_proto::{
    AgentChoice, CheckAgents, CommitSpec, Executor, FinishKind, MergeSpec, OnDone, PlanSpec, StageKind,
    StageOptions, StageSpec, Step, StepKind, TestsBy,
};
use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
use serde::de::{DeserializeOwned, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::check::{check, clean};

const MAX_PARALLEL: usize = 3;
/// What happens at the end if the plan does not say it.
const FINISH: [FinishKind; 4] = [FinishKind::Commit, FinishKind::Merge, FinishKind::Tests, FinishKind::Clean];

/// The files that a plan mentions, each one once: their text has to come with it.
pub fn mentioned(text: &str) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Plan {
        stages: Option<Vec<Stage>>,
    }
    #[derive(Deserialize)]
    struct Stage {
        prompt_file: Option<String>,
    }
    let mut files: Vec<String> = vec![];
    let stages = read::<Plan>(text)?.stages.unwrap_or_default();
    for file in stages.into_iter().filter_map(|stage| stage.prompt_file) {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(files)
}

/// The plan of a `plan.yml`, checked. `files` has the text of the ones that it
/// mentions, by the name that it uses.
pub fn parse(text: &str, files: &BTreeMap<String, String>) -> Result<PlanSpec> {
    let plan: RawPlan = read(text)?;
    let max_parallel = plan.max_parallel.map(|max| count("max_parallel", max)).transpose()?;
    let agents = plan.check_agents.unwrap_or_default();
    let stages = plan.stages.unwrap_or_default().into_iter();
    let mut spec = PlanSpec {
        name: plan.name.unwrap_or_default(),
        title: plan.title.unwrap_or_default(),
        description: plan.description.unwrap_or_default(),
        base: plan.base,
        max_parallel: max_parallel.map_or(MAX_PARALLEL, |max| max as usize),
        defaults: plan.defaults.unwrap_or_default().defaults().context("defaults")?,
        check_agents: CheckAgents {
            review: agents.review.unwrap_or_default().choice().context("check_agents.review")?,
            tests: agents.tests.unwrap_or_default().choice().context("check_agents.tests")?,
        },
        conflict_agent: plan.conflict_agent.unwrap_or_default().choice().context("conflict_agent")?,
        stages: stages.map(|stage| stage.stage(files)).collect::<Result<_>>()?,
        merge: plan.merge.unwrap_or_default().merge(),
        finish: match plan.finish {
            Some(steps) => finish(&steps)?,
            None => FINISH.into(),
        },
    };
    clean(&mut spec);
    check(&spec)?;
    Ok(spec)
}

fn read<T: DeserializeOwned>(text: &str) -> Result<T> {
    // It says the line; the snippet around it does not fit in a message.
    serde_saphyr::from_str(text)
        .map_err(|error| anyhow!("it is not a valid plan: {}", error.without_snippet()))
}

fn count(name: &str, number: i64) -> Result<u32> {
    u32::try_from(number).ok().with_context(|| format!("{name} cannot be {number}"))
}

fn finish(steps: &[String]) -> Result<Vec<FinishKind>> {
    let mut finish = vec![];
    for step in steps {
        let kind = match step.as_str() {
            "commit" => FinishKind::Commit,
            "merge" => FinishKind::Merge,
            "tests" => FinishKind::Tests,
            "push" => FinishKind::Push,
            "pr" => FinishKind::Pr,
            "clean" => FinishKind::Clean,
            _ => bail!("finish: unknown step \"{step}\": use commit, merge, tests, push, pr and clean"),
        };
        ensure!(!finish.contains(&kind), "finish: \"{step}\" is there twice");
        finish.push(kind);
    }
    Ok(finish)
}

/// A key that plans had before: it says what to do now, instead of just being
/// unknown.
type Gone = Option<IgnoredAny>;

fn gone(key: &str, value: Gone, instead: &str) -> Result<()> {
    ensure!(value.is_none(), "\"{key}\" does not exist any more: {instead}");
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawPlan {
    name: Option<String>,
    title: Option<String>,
    description: Option<String>,
    base: Option<String>,
    max_parallel: Option<i64>,
    defaults: Option<RawStage>,
    check_agents: Option<RawCheckAgents>,
    conflict_agent: Option<RawAgent>,
    stages: Option<Vec<RawStage>>,
    merge: Option<RawMerge>,
    finish: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawCheckAgents {
    review: Option<RawAgent>,
    tests: Option<RawAgent>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawAgent {
    backend: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    acp_policy: Gone,
}

impl RawAgent {
    fn choice(self) -> Result<AgentChoice> {
        gone("acp_policy", self.acp_policy, "better-code decides what the agents can do")?;
        Ok(AgentChoice { backend: self.backend, model: self.model, effort: self.effort })
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawMerge {
    order: Option<Vec<String>>,
    instructions: Option<String>,
    branch: Option<String>,
    pr_base: Option<String>,
    pr_title: Option<String>,
    pr_body: Option<String>,
}

impl RawMerge {
    fn merge(self) -> MergeSpec {
        MergeSpec {
            order: self.order.unwrap_or_default(),
            instructions: self.instructions.unwrap_or_default(),
            branch: self.branch,
            pr_base: self.pr_base,
            pr_title: self.pr_title,
            pr_body: self.pr_body,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawCommit {
    message: Option<String>,
    messages: Option<BTreeMap<String, String>>,
    files: Gone,
}

impl RawCommit {
    fn commit(self) -> Result<CommitSpec> {
        gone("files", self.files, "everything that a stage changes is committed")?;
        Ok(CommitSpec { message: self.message, messages: self.messages.unwrap_or_default() })
    }
}

/// A stage, or the defaults: serde cannot refuse unknown keys in a struct that
/// has another one inside.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawStage {
    id: Option<String>,
    title: Option<String>,
    kind: Option<StageKind>,
    prompt: Option<String>,
    prompt_file: Option<String>,
    folders: Option<Vec<String>>,
    depends_on: Option<Vec<String>>,
    commit: Option<RawCommit>,
    criteria: Option<Vec<String>>,
    executor: Option<Executor>,
    backend: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    checks: Option<Vec<Group>>,
    steps: Option<Vec<Group>>,
    on_done: Option<OnDone>,
    max_rounds: Option<i64>,
    permission_mode: Option<String>,
    compact_above: Option<i64>,
    tests_by: Option<TestsBy>,
    compact: Gone,
}

impl RawStage {
    fn defaults(self) -> Result<StageOptions> {
        for (key, there) in [
            ("id", self.id.is_some()),
            ("title", self.title.is_some()),
            ("kind", self.kind.is_some()),
            ("prompt", self.prompt.is_some()),
            ("prompt_file", self.prompt_file.is_some()),
            ("folders", self.folders.is_some()),
            ("depends_on", self.depends_on.is_some()),
            ("commit", self.commit.is_some()),
            ("criteria", self.criteria.is_some()),
        ] {
            ensure!(!there, "\"{key}\" belongs to each stage");
        }
        self.options()
    }

    fn stage(mut self, files: &BTreeMap<String, String>) -> Result<StageSpec> {
        let id = self.id.take().unwrap_or_default();
        self.with_id(&id, files).with_context(|| format!("stage {id}"))
    }

    fn with_id(mut self, id: &str, files: &BTreeMap<String, String>) -> Result<StageSpec> {
        let mut prompt = self.prompt.take().unwrap_or_default().trim().to_owned();
        if let Some(file) = self.prompt_file.take() {
            let path = Path::new(&file);
            let inside =
                path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
            ensure!(
                inside,
                "the file \"{file}\" has to be next to the plan: without \"..\", and not absolute"
            );
            let text = files.get(&file).with_context(|| format!("the file \"{file}\" is missing"))?;
            prompt = format!("{prompt}\n\n{}", text.trim());
        }
        Ok(StageSpec {
            id: id.to_owned(),
            title: self.title.take().unwrap_or_default(),
            kind: self.kind.unwrap_or_default(),
            prompt,
            folders: self.folders.take().unwrap_or_default(),
            depends_on: self.depends_on.take().unwrap_or_default(),
            commit: self.commit.take().unwrap_or_default().commit().context("commit")?,
            criteria: criteria(self.criteria.take().unwrap_or_default()).context("criteria")?,
            options: self.options()?,
        })
    }

    fn options(self) -> Result<StageOptions> {
        gone("compact", self.compact, "use \"compact_above\", a percentage of the context")?;
        let groups = match (self.checks, self.steps) {
            (Some(_), Some(_)) => bail!("\"steps\" is another name for \"checks\": use only one"),
            (checks, steps) => checks.or(steps),
        };
        let checks = groups.map(|groups| groups.into_iter().map(Group::steps).collect::<Result<_>>());
        let above = self.compact_above.map(|above| {
            u8::try_from(above)
                .with_context(|| format!("compact_above is a percentage: it cannot be {above}"))
        });
        Ok(StageOptions {
            executor: self.executor,
            agent: AgentChoice { backend: self.backend, model: self.model, effort: self.effort },
            checks: checks.transpose()?,
            on_done: self.on_done,
            max_rounds: self.max_rounds.map(|max| count("max_rounds", max)).transpose()?,
            permission_mode: self.permission_mode,
            compact_above: above.transpose()?,
            tests_by: self.tests_by,
        })
    }
}

/// The acceptance criteria of a stage: each one a sentence that can be checked,
/// and not the same as another.
pub(super) fn criteria(list: Vec<String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for text in list {
        let text = text.trim().to_owned();
        ensure!(!text.is_empty(), "a criterion is empty: say what the stage has to do");
        ensure!(!out.contains(&text), "the criterion \"{text}\" is there twice");
        out.push(text);
    }
    Ok(out)
}

/// Checks that run at the same time. One alone does not need a list.
struct Group(Vec<Check>);

impl Group {
    fn steps(self) -> Result<Vec<Step>> {
        self.0.into_iter().map(Check::step).collect()
    }
}

enum Check {
    Name(String),
    Step(Box<RawStep>),
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawStep {
    name: Option<String>,
    kind: Option<StepKind>,
    prompt: Option<String>,
    edits: Option<bool>,
    backend: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    role: Gone,
    acp_policy: Gone,
}

impl Check {
    fn step(self) -> Result<Step> {
        let step = match self {
            Self::Name(name) => {
                let kind = preset(&name).with_context(|| {
                    format!("unknown check \"{name}\": use review, tests, or one with a name and a prompt")
                })?;
                return Ok(Step::new(kind));
            }
            Self::Step(step) => step,
        };
        gone("role", step.role, "use \"kind\", or only the name")?;
        let agent = RawAgent {
            backend: step.backend,
            model: step.model,
            effort: step.effort,
            acp_policy: step.acp_policy,
        };
        let name = step.name.unwrap_or_default();
        let kind = step.kind.or_else(|| preset(&name)).unwrap_or(StepKind::Custom);
        let prompt = step.prompt.unwrap_or_default();
        let edits = step.edits.unwrap_or_default();
        if kind != StepKind::Custom {
            let own = Step::new(kind).name;
            ensure!(
                prompt.trim().is_empty() && !edits,
                "the check \"{own}\" has its own instructions: give another name to one with a prompt or edits"
            );
        }
        Ok(Step { name, kind, prompt, edits, choice: agent.choice()? })
    }
}

/// What a check does if its name is enough to know it.
fn preset(name: &str) -> Option<StepKind> {
    match name.trim() {
        "review" => Some(StepKind::Review),
        "tests" => Some(StepKind::Tests),
        _ => None,
    }
}

// By hand, because the errors of an untagged enum don't say what is wrong.
impl<'de> Deserialize<'de> for Group {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Group;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the name of a check, a check, or a list of them")
            }

            fn visit_str<E>(self, name: &str) -> Result<Group, E> {
                Ok(Group(vec![Check::Name(name.to_owned())]))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Group, A::Error> {
                let step = RawStep::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Group(vec![Check::Step(Box::new(step))]))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, list: A) -> Result<Group, A::Error> {
                Vec::deserialize(SeqAccessDeserializer::new(list)).map(Group)
            }
        }
        deserializer.deserialize_any(Any)
    }
}

impl<'de> Deserialize<'de> for Check {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Any;
        impl<'de> Visitor<'de> for Any {
            type Value = Check;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the name of a check, or a check")
            }

            fn visit_str<E>(self, name: &str) -> Result<Check, E> {
                Ok(Check::Name(name.to_owned()))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Check, A::Error> {
                RawStep::deserialize(MapAccessDeserializer::new(map)).map(|step| Check::Step(Box::new(step)))
            }
        }
        deserializer.deserialize_any(Any)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{fails, spec};
    use super::*;

    fn parsed(text: &str) -> Result<PlanSpec> {
        parse(text, &BTreeMap::new())
    }

    /// A plan with one stage, which also has this.
    fn stage(more: &str) -> String {
        format!("name: x\nstages:\n- {{id: a, prompt: p, {more}}}\n")
    }

    #[test]
    fn the_files_that_a_plan_mentions() {
        let plan = "name: m9\nstages:\n  - {id: a, prompt_file: a.md}\n  - {id: b, prompt: x, z: [1]}\n  - {id: c, prompt_file: a.md}\n";
        assert_eq!(mentioned(plan).unwrap(), ["a.md"]);
        assert_eq!(mentioned("name: m9").unwrap(), [""; 0]);
        assert!(mentioned("stages: [").is_err());
    }

    /// each case with what it has to say. The
    /// files of a commit are refused for another reason: they don't exist now.
    #[test]
    fn bad_plans_say_why() {
        let a = "stages:\n- {id: a, prompt: p}\n";
        for (text, why) in [
            (
                "name: x\nstages:\n- {id: a, prompt: p, depends_on: [b]}\n- {id: b, prompt: p, depends_on: [a]}\n",
                "dependency cycle: a → b → a",
            ),
            (&stage("depends_on: [z]"), "stage a: there is no stage \"z\" to depend on"),
            ("name: x\nstages:\n- {id: a, prompt: p}\n- {id: a, prompt: p}\n", "two stages are called \"a\""),
            ("name: x\nstages:\n- {id: a}\n", "stage a: it needs a prompt"),
            ("name: x\nstages:\n- {id: 'a b', prompt: p}\n", "\"a b\" cannot be the id of a stage"),
            (&format!("name: ../x\n{a}"), "\"../x\" cannot be the name of a plan"),
            (&stage("executor: robot"), "unknown variant `robot`"),
            (&stage("checks: [lint]"), "unknown check \"lint\""),
            (&stage("backend: opencode"), "stage a: a session is always claude"),
            ("name: x\nstages:\n- {id: a, kind: checkpoint}\n", "stage a: a checkpoint needs depends_on"),
            (&format!("name: x\n{a}merge: {{order: [z]}}\n"), "merge.order: there is no stage \"z\""),
            ("name: x\nstagez: []\n", "unknown field `stagez`"),
            ("name: x\n", "it has no stages"),
            (&stage("commit: {files: [a.go]}"), "stage a: commit: \"files\" does not exist any more"),
            (&stage("commit: {message: m, files: [/etc/x]}"), "\"files\" does not exist any more"),
            (&stage("commit: {message: m, files: [../x]}"), "\"files\" does not exist any more"),
            (&format!("name: x\nfinish: [deploy]\n{a}"), "finish: unknown step \"deploy\""),
            (&format!("name: x\nfinish: [merge, merge, commit]\n{a}"), "finish: \"merge\" is there twice"),
            (&format!("name: x\nfinish: [merge]\n{a}"), "finish: merge needs commit"),
            (&format!("name: x\nfinish: [commit, pr]\n{a}"), "finish: pr needs merge"),
            (&format!("name: x\nfinish: [commit, push]\n{a}"), "finish: push needs merge"),
            (
                &format!("name: x\nfinish: [tests]\n{a}- {{id: b, prompt: p, depends_on: [a]}}\n"),
                "finish: without commit",
            ),
            (
                &format!("name: x\nfinish: [commit, merge, pr]\nmerge: {{branch: 'a b'}}\n{a}"),
                "merge.branch: \"a b\" cannot be a branch",
            ),
            (&stage("tests_by: foo"), "unknown variant `foo`"),
            (&stage("criteria: ['  ']"), "stage a: criteria: a criterion is empty"),
            (&stage("criteria: [x, x]"), "the criterion \"x\" is there twice"),
        ] {
            fails(parsed(text), why);
        }
    }

    #[test]
    fn typos_and_old_keys_are_not_ignored() {
        for (text, why) in [
            (stage("promt: x"), "unknown field `promt`"),
            (stage("commit: {msg: x}"), "unknown field `msg`"),
            (stage("handoff: x"), "unknown field `handoff`"),
            (stage("checks: [{name: docs, promt: x}]"), "unknown field `promt`"),
            (stage("checks: [[{name: docs, promt: x}]]"), "unknown field `promt`"),
            (
                stage("compact: {threshold: 50}"),
                "stage a: \"compact\" does not exist any more: use \"compact_above\"",
            ),
            (stage("checks: [{role: tests}]"), "\"role\" does not exist any more"),
            (stage("checks: [{name: tests, acp_policy: strict}]"), "\"acp_policy\" does not exist any more"),
            (format!("{}merge: {{squash: true}}\n", stage("")), "unknown field `squash`"),
            (format!("{}check_agents: {{lint: {{}}}}\n", stage("")), "unknown field `lint`"),
            (
                format!("{}check_agents: {{tests: {{acp_policy: auto}}}}\n", stage("")),
                "check_agents.tests: \"acp_policy\" does not exist any more",
            ),
            (format!("{}conflict_agent: {{agent: x}}\n", stage("")), "unknown field `agent`"),
            (format!("{}defaults: {{prompt: x}}\n", stage("")), "defaults: \"prompt\" belongs to each stage"),
            (format!("{}defaults: {{compact: {{}}}}\n", stage("")), "defaults: \"compact\" does not exist"),
            (format!("{}finish: [integrate]\n", stage("")), "unknown step \"integrate\""),
            (
                format!("{}defaults: {{criteria: [x]}}\n", stage("")),
                "defaults: \"criteria\" belongs to each stage",
            ),
            (format!("{}name: y\n", stage("")), "duplicate mapping key"),
            ("name: [".into(), "it is not a valid plan"),
        ] {
            fails(parsed(&text), why);
        }
    }

    #[test]
    fn numbers_out_of_range() {
        for (more, why) in [
            ("max_rounds: -1", "max_rounds cannot be -1"),
            ("compact_above: 101", "stage a: compact_above is a percentage"),
            ("compact_above: 300", "it cannot be 300"),
            ("compact_above: -1", "it cannot be -1"),
        ] {
            fails(parsed(&stage(more)), why);
        }
        for max in [0, -1] {
            fails(parsed(&format!("max_parallel: {max}\n{}", stage(""))), "max_parallel");
        }
    }

    #[test]
    fn what_a_plan_does_not_say() {
        let plan = spec("name: x\ntitle:\nstages:\n- {id: 1.10, prompt: p}\n");
        assert_eq!((plan.max_parallel, plan.base.as_deref(), plan.title.as_str()), (3, None, ""));
        assert_eq!((plan.stages[0].id.as_str(), plan.stages[0].kind), ("1.10", StageKind::Task));
        assert_eq!(plan.stages[0].options, StageOptions::default());
        assert_eq!(plan.defaults, StageOptions::default());
    }

    #[test]
    fn texts_are_trimmed() {
        let plan = spec(
            "name: ' x '\ntitle: ' T '\nbase: ' '\nstages:\n- id: a\n  prompt: |\n\n    do it\n\n\
             \x20 model: ' '\n  permission_mode: ''\n  folders: [' api ']\n  commit:\n    message: |\n      feat: x\n\n      why\n\
             \x20   messages: {' web ': ' fix: y '}\n",
        );
        let stage = &plan.stages[0];
        assert_eq!((plan.name.as_str(), plan.title.as_str(), &plan.base), ("x", "T", &None));
        assert_eq!((stage.prompt.as_str(), stage.folders.join(",")), ("do it", "api".into()));
        assert_eq!((&stage.options.agent.model, &stage.options.permission_mode), (&None, &None));
        assert_eq!(stage.commit.message.as_deref(), Some("feat: x\n\nwhy"));
        assert_eq!(stage.commit.messages["web"], "fix: y");
    }

    #[test]
    fn a_prompt_can_come_from_a_file() {
        let files =
            BTreeMap::from([("p/a.md".to_owned(), "\nthe rest\n".to_owned()), ("e.md".into(), " ".into())]);
        let with = |more: &str| parse(&format!("name: x\nstages:\n- {{id: a, {more}}}\n"), &files);
        assert_eq!(with("prompt_file: p/a.md").unwrap().stages[0].prompt, "the rest");
        let both = with("prompt: ' first ', prompt_file: p/a.md").unwrap();
        assert_eq!(both.stages[0].prompt, "first\n\nthe rest");
        fails(with("prompt_file: b.md"), "stage a: the file \"b.md\" is missing");
        fails(with("prompt_file: /p/a.md"), "has to be next to the plan");
        fails(with("prompt_file: p/../../a.md"), "has to be next to the plan");
        fails(with("prompt_file: e.md"), "it needs a prompt");
    }

    #[test]
    fn the_end_has_everything_that_it_needs() {
        use FinishKind::*;
        for (finish, steps) in [
            ("", vec![Commit, Merge, Tests, Integrate, Clean]),
            ("finish: []\n", vec![]),
            ("finish: [pr, commit, merge]\n", vec![Commit, Merge, Integrate, Push, Pr]),
            ("finish: [clean, tests]\n", vec![Tests, Clean]),
            ("finish: [commit, merge, push]\n", vec![Commit, Merge, Integrate, Push]),
        ] {
            assert_eq!(spec(&format!("{finish}{}", stage(""))).finish, steps, "{finish}");
        }
    }

    #[test]
    fn checks_are_names_lists_and_objects() {
        let checks = |list: &str| {
            parsed(&stage(&format!("checks: {list}"))).map(|p| p.stages[0].options.checks.clone())
        };
        let review = Step::new(StepKind::Review);
        let tests = Step::new(StepKind::Tests);
        assert_eq!(checks("[]").unwrap(), Some(vec![]));
        assert_eq!(
            checks("[review, [tests]]").unwrap(),
            Some(vec![vec![review.clone()], vec![tests.clone()]])
        );
        let docs = "{name: docs, prompt: ' look ', edits: true, backend: codex, model: m, effort: low}";
        let docs_step = Step {
            name: "docs".into(),
            kind: StepKind::Custom,
            prompt: "look".into(),
            edits: true,
            choice: AgentChoice {
                backend: Some("codex".into()),
                model: Some("m".into()),
                effort: Some("low".into()),
            },
        };
        assert_eq!(
            checks(&format!("[[review, {docs}], tests]")).unwrap(),
            Some(vec![vec![review, docs_step], vec![tests]])
        );
        let own = checks("[{name: review, model: opus}, {name: security, kind: review}, {kind: tests}]");
        let own: Vec<Step> = own.unwrap().unwrap().concat();
        assert_eq!(own.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["review", "security", "tests"]);
        assert_eq!(
            own.iter().map(|s| s.kind).collect::<Vec<_>>(),
            [StepKind::Review, StepKind::Review, StepKind::Tests]
        );
        for (list, why) in [
            ("[{name: docs}]", "stage a: the check \"docs\" needs a prompt"),
            ("[{prompt: x}]", "cannot be the name of a check"),
            ("[{name: review, prompt: x}]", "has its own instructions"),
            ("[{name: tests, edits: true}]", "has its own instructions"),
            ("[review, {name: Review, prompt: x}]", "two checks are called"),
            ("[[]]", "a group of checks is empty"),
            ("[[[review]]]", "it is not a valid plan"),
            ("review", "it is not a valid plan"),
            ("[], steps: []", "use only one"),
        ] {
            fails(checks(list), why);
        }
    }
}
