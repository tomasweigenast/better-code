//! The acceptance criteria of a stage: what each one says, and what has
//! checked it. A criterion is proven by a test that passed, or reviewed when a
//! review agent says so and on what it based that. Nothing else proves one.

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{Plan, PlanSpec, PlanStage, Proof, StageCriteria, StageKind, StageSpec};

/// What has checked the criterion `number` (from 1) of a stage. Missing
/// proofs are unverified.
pub fn proof(stage: &PlanStage, number: usize) -> Proof {
    number.checked_sub(1).and_then(|at| stage.proofs.get(at)).cloned().unwrap_or_default()
}

/// Records what checked the criterion `number` (from 1) of a stage. Only the
/// stage that has that many criteria can take it.
pub fn prove(plan: &mut Plan, stage: &str, number: usize, proof: Proof) -> Result<()> {
    let spec = plan.spec.stage(stage).ok_or_else(|| anyhow::anyhow!("there is no stage \"{stage}\""))?;
    let count = spec.criteria.len();
    ensure!(count > 0, "stage {stage} has no criteria");
    ensure!(
        (1..=count).contains(&number),
        "stage {stage} has {count} criteria: the number has to be from 1 to {count}"
    );
    let state = plan.stage_mut(stage).ok_or_else(|| anyhow::anyhow!("there is no stage \"{stage}\""))?;
    state.proofs.resize(count, Proof::Unverified);
    state.proofs[number - 1] = proof;
    Ok(())
}

/// Forgets what the last round of checks of a stage said of its criteria,
/// before a new round runs: a test that ran before may not prove the code now.
pub fn forget_reviews(plan: &mut Plan, stage: &str) {
    if let Some(state) = plan.stage_mut(stage) {
        for proof in &mut state.proofs {
            *proof = Proof::Unverified;
        }
    }
}

/// The criteria of a stage, numbered, one in each line, as the prompts list them.
pub fn numbered(stage: &StageSpec) -> String {
    let lines = stage.criteria.iter().enumerate().map(|(at, text)| format!("{}. {text}", at + 1));
    lines.collect::<Vec<_>>().join("\n")
}

/// All the criteria of the task stages, as a sheet to read and correct at once:
/// a `## <stage>` line, then one `- <criterion>` line for each.
pub fn sheet(spec: &PlanSpec) -> String {
    let mut out = String::new();
    for stage in spec.stages.iter().filter(|stage| stage.kind == StageKind::Task) {
        out.push_str(&format!("## {}\n", stage.id));
        for text in &stage.criteria {
            out.push_str(&format!("- {text}\n"));
        }
    }
    out
}

/// What a sheet says, by stage, in the order it lists them. It is checked
/// against the plan by [`set_criteria`](super::set_criteria).
pub fn parse_sheet(text: &str) -> Result<Vec<StageCriteria>> {
    let mut out: Vec<StageCriteria> = vec![];
    for (at, line) in text.lines().enumerate() {
        let (number, line) = (at + 1, line.trim());
        if line.is_empty() {
            continue;
        }
        if let Some(id) = line.strip_prefix("##") {
            let id = id.trim().to_owned();
            ensure!(!id.is_empty(), "line {number}: the stage has no id after \"##\"");
            ensure!(
                !out.iter().any(|stage| stage.stage == id),
                "line {number}: the stage {id} is there twice"
            );
            out.push(StageCriteria { stage: id, criteria: vec![] });
        } else if let Some(text) = bullet(line) {
            let Some(stage) = out.last_mut() else {
                bail!("line {number}: a criterion goes under its stage: start with \"## <stage>\"")
            };
            stage.criteria.push(text.trim().to_owned());
        } else {
            bail!("line {number}: write each criterion as \"- <sentence>\" under its stage")
        }
    }
    for stage in &mut out {
        stage.criteria = super::format::criteria(std::mem::take(&mut stage.criteria))
            .with_context(|| format!("stage {}", stage.stage))?;
    }
    Ok(out)
}

/// The text of a line that starts with a bullet, even an empty one.
fn bullet(line: &str) -> Option<&str> {
    let rest = line.strip_prefix(['-', '*'])?;
    (rest.is_empty() || rest.starts_with(' ')).then(|| rest.trim())
}

/// The text of the criterion `number` (from 1), if the stage has it.
pub fn text(stage: &StageSpec, number: usize) -> Option<&str> {
    number.checked_sub(1).and_then(|at| stage.criteria.get(at)).map(String::as_str)
}

/// How a proof reads in a list.
pub fn label(proof: &Proof) -> &'static str {
    match proof {
        Proof::Tested { .. } => "tested",
        Proof::Reviewed { .. } => "reviewed",
        Proof::Unmet { .. } => "not met",
        Proof::Unverified => "unverified",
    }
}

/// The reason or the test that goes with a proof, if it has one.
pub fn evidence(proof: &Proof) -> &str {
    match proof {
        Proof::Tested { test } => test,
        Proof::Reviewed { basis } => basis,
        Proof::Unmet { why } => why,
        Proof::Unverified => "",
    }
}

/// How much a proof says it is checked, to read the unverified ones first.
fn rank(proof: &Proof) -> u8 {
    match proof {
        Proof::Unverified => 0,
        Proof::Unmet { .. } => 1,
        Proof::Reviewed { .. } => 2,
        Proof::Tested { .. } => 3,
    }
}

/// The criteria of a stage with their proofs, the unverified ones first.
pub fn listed(stage: &StageSpec, state: Option<&PlanStage>) -> Vec<(usize, String, Proof)> {
    let mut all: Vec<_> = stage
        .criteria
        .iter()
        .enumerate()
        .map(|(at, text)| {
            let proof = state.map_or(Proof::Unverified, |state| proof(state, at + 1));
            (at + 1, text.clone(), proof)
        })
        .collect();
    all.sort_by_key(|(_, _, proof)| rank(proof));
    all
}

#[cfg(test)]
mod tests {
    use super::super::set_criteria;
    use super::super::testing::{draft, started};
    use super::*;
    use bc_proto::StageStatus;

    const PLAN: &str =
        "name: x\nstages:\n- id: a\n  prompt: p\n  criteria: [first, second]\n- id: b\n  prompt: p\n";

    #[test]
    fn a_proof_is_kept_by_its_number() {
        let mut plan = draft(PLAN);
        prove(&mut plan, "a", 2, Proof::Reviewed { basis: "read it".into() }).unwrap();
        let stage = plan.stage("a").unwrap();
        assert_eq!(proof(stage, 1), Proof::Unverified);
        assert_eq!(proof(stage, 2), Proof::Reviewed { basis: "read it".into() });
        assert_eq!(proof(stage, 9), Proof::Unverified);
        assert_eq!(proof(stage, 0), Proof::Unverified);
    }

    #[test]
    fn only_a_criterion_that_exists_can_be_proven() {
        let mut plan = started(PLAN);
        let unmet = || Proof::Unmet { why: "no".into() };
        for (stage, number, why) in [
            ("a", 0, "from 1 to 2"),
            ("a", 3, "stage a has 2 criteria"),
            ("b", 1, "stage b has no criteria"),
            ("z", 1, "there is no stage \"z\""),
        ] {
            let error = prove(&mut plan, stage, number, unmet()).unwrap_err();
            assert!(format!("{error:#}").contains(why), "{error:#}");
        }
    }

    #[test]
    fn criteria_are_trimmed_and_kept_in_order() {
        let spec = super::super::testing::spec(
            "name: x\nstages:\n- id: a\n  prompt: p\n  criteria: ['  one  ', two]\n",
        );
        assert_eq!(spec.stages[0].criteria, ["one", "two"]);
    }

    #[test]
    fn the_unverified_come_first() {
        let mut plan = started(PLAN);
        prove(&mut plan, "a", 1, Proof::Tested { test: "t".into() }).unwrap();
        let spec = plan.spec.stage("a").unwrap();
        let listed = listed(spec, plan.stage("a"));
        let order: Vec<usize> = listed.iter().map(|(number, _, _)| *number).collect();
        assert_eq!(order, [2, 1]);
        assert_eq!(label(&listed[1].2), "tested");
        assert_eq!(evidence(&listed[1].2), "t");
    }

    #[test]
    fn a_new_round_forgets_what_the_last_one_said_tests_included() {
        let mut plan = started(PLAN);
        prove(&mut plan, "a", 1, Proof::Tested { test: "t".into() }).unwrap();
        prove(&mut plan, "a", 2, Proof::Unmet { why: "no".into() }).unwrap();
        forget_reviews(&mut plan, "a");
        let stage = plan.stage("a").unwrap();
        assert_eq!(proof(stage, 1), Proof::Unverified, "an old test is not run again by this round");
        assert_eq!(proof(stage, 2), Proof::Unverified);
    }

    #[test]
    fn the_criteria_are_numbered_for_a_prompt() {
        let spec = super::super::testing::spec(PLAN);
        assert_eq!(numbered(&spec.stages[0]), "1. first\n2. second");
        assert_eq!(numbered(&spec.stages[1]), "");
    }

    #[test]
    fn the_sheet_lists_each_task_stage_and_reads_back() {
        let spec = super::super::testing::spec(&format!(
            "{PLAN}- {{id: c, kind: checkpoint, depends_on: [a, b]}}\n"
        ));
        let text = sheet(&spec);
        assert_eq!(text, "## a\n- first\n- second\n## b\n");
        let read = parse_sheet(&text).unwrap();
        assert_eq!(
            read[0],
            StageCriteria { stage: "a".into(), criteria: vec!["first".into(), "second".into()] }
        );
        assert_eq!(read[1], StageCriteria { stage: "b".into(), criteria: vec![] });
    }

    #[test]
    fn a_sheet_that_is_not_right_says_where() {
        for (text, why) in [
            ("- first\n## a\n", "line 1: a criterion goes under its stage"),
            ("## a\nfirst\n", "line 2: write each criterion as"),
            ("## \n", "line 1: the stage has no id"),
            ("## a\n## a\n", "line 2: the stage a is there twice"),
            ("## a\n- \n", "stage a: a criterion is empty"),
            ("## a\n- x\n- x\n", "the criterion \"x\" is there twice"),
        ] {
            let error = parse_sheet(text).unwrap_err();
            assert!(format!("{error:#}").contains(why), "{error:#}");
        }
    }

    #[test]
    fn the_criteria_of_stages_that_run_do_not_change() {
        let mut plan = started(PLAN);
        plan.stage_mut("a").unwrap().status = StageStatus::Running;
        let change = |stage: &str, criteria: &[&str]| StageCriteria {
            stage: stage.into(),
            criteria: criteria.iter().map(|c| c.to_string()).collect(),
        };
        // The stage that runs keeps its criteria: naming them again is fine.
        set_criteria(&mut plan, vec![change("a", &["first", "second"])]).unwrap();
        let error = set_criteria(&mut plan, vec![change("a", &["other"])]).unwrap_err();
        assert!(format!("{error:#}").contains("its criteria cannot change"), "{error:#}");
    }

    #[test]
    fn a_plan_that_has_not_started_changes_all_of_its_criteria_at_once() {
        let mut plan = draft(PLAN);
        let changes = vec![
            StageCriteria { stage: "a".into(), criteria: vec!["only".into()] },
            StageCriteria { stage: "b".into(), criteria: vec!["new".into()] },
        ];
        set_criteria(&mut plan, changes).unwrap();
        assert_eq!(plan.spec.stage("a").unwrap().criteria, ["only"]);
        assert_eq!(plan.spec.stage("b").unwrap().criteria, ["new"]);
        let missing = vec![
            StageCriteria { stage: "a".into(), criteria: vec!["left".into()] },
            StageCriteria { stage: "z".into(), criteria: vec![] },
        ];
        assert!(set_criteria(&mut plan, missing).is_err());
        assert_eq!(plan.spec.stage("a").unwrap().criteria, ["only"], "all or none");
    }
}
