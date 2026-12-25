//! The criteria of a plan that has not started: read and corrected in its
//! sheet, saved, and started with; and what checked them, in a stage and at
//! the end.

use bc_proto::{Origin, Plan, PlanStatus, Proof, StageCriteria};

use gpui_kit::test::TestQueryExt;
use gpui_kit::{ClipboardItem, Modifiers, VisualTestContext};

use super::*;
use crate::model::plan::tests::plan;

impl Ui<'_> {
    fn put(&mut self, plan: Plan) {
        self.link.change(Change::Plan(Box::new(plan)));
        self.settle();
    }

    /// The text of a row, as a copy of all of it gives it.
    fn typed_in(&mut self, row: &'static str) -> String {
        self.click(row);
        self.press("cmd-a");
        self.press("cmd-c");
        self.cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default()
    }

    /// What was asked, without what the views read by themselves.
    fn asked_to_change(&mut self) -> Vec<Value> {
        let reads = ["plan_agents", "stage_changes", "stage_diff"];
        let mut asked = self.link.asked();
        asked.retain(|request| !reads.contains(&request["op"].as_str().unwrap_or_default()));
        asked
    }
}

/// `a` has two criteria, `b` none and `c` one.
fn with_criteria(status: PlanStatus) -> Plan {
    let mut plan = plan("m", status);
    plan.spec.stages[0].criteria = vec!["Each line has its total".into(), "A zero price gives zero".into()];
    plan.spec.stages[2].criteria = vec!["The total is shown".into()];
    plan
}

/// The request that saves the criteria of `a`, `b` and `c`.
fn saved(a: &[&str], b: &[&str], c: &[&str]) -> Value {
    let stages = [("a", a), ("b", b), ("c", c)].map(|(stage, criteria)| StageCriteria {
        stage: stage.into(),
        criteria: criteria.iter().map(|text| text.to_string()).collect(),
    });
    json!({ "op": "set_criteria", "origin": Origin::default(), "plan": "m", "stages": stages })
}

fn start() -> Value {
    json!({ "op": "start_plan", "origin": Origin::default(), "plan": "m" })
}

/// The plan, opened from the sidebar, with its criteria sheet on top.
async fn sheet(cx: &mut TestAppContext, plan: Plan) -> Ui<'_> {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.put(plan);
    ui.click("plan-m");
    assert_eq!(ui.tabs(), "[plan-m]");
    ui
}

#[gpui_kit::test]
async fn the_criteria_of_all_stages_are_read_at_once(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    // Each criterion is its own row, and a stage without any says so.
    assert!(ui.sees("criterion-0") && ui.sees("criterion-1") && ui.sees("criterion-2"));
    assert!(!ui.sees("criterion-3"));
    assert_eq!(ui.typed_in("criterion-0"), "Each line has its total");
    assert_eq!(ui.typed_in("criterion-2"), "The total is shown");
    assert!(ui.sees("add-criterion-b"), "a stage without criteria can get one");
    assert!(ui.sees("stage-empty-b"), "and it says that it has none");
    assert!(ui.disabled("save-criteria"));
}

#[gpui_kit::test]
async fn criteria_are_edited_added_removed_and_saved_at_once(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-0");
    ui.press("cmd-a");
    ui.input("Each line has its total in cents");
    ui.click("remove-criterion-1");
    ui.click("add-criterion-b");
    ui.input("A new one");
    assert!(!ui.disabled("save-criteria"));
    ui.click("save-criteria");
    ui.settle();
    assert_eq!(
        ui.asked_to_change(),
        [saved(&["Each line has its total in cents"], &["A new one"], &["The total is shown"])]
    );
    assert!(ui.disabled("save-criteria"), "what was saved is not changed again");
}

#[gpui_kit::test]
async fn enter_adds_a_row_under_the_one_that_was_typed_in(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-0");
    ui.press("enter");
    assert!(ui.sees("criterion-3"), "the new row is the fourth one");
    ui.input("Between");
    ui.click("save-criteria");
    ui.settle();
    assert_eq!(
        ui.asked_to_change(),
        [saved(
            &["Each line has its total", "Between", "A zero price gives zero"],
            &[],
            &["The total is shown"]
        )]
    );
}

#[gpui_kit::test]
async fn a_criterion_pasted_in_several_lines_is_saved_as_one(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-2");
    ui.press("cmd-a");
    ui.cx.write_to_clipboard(ClipboardItem::new_string("The total is shown\n\n  and in cents ".into()));
    ui.press("cmd-v");
    ui.click("save-criteria");
    ui.settle();
    let first = ["Each line has its total", "A zero price gives zero"];
    assert_eq!(ui.asked_to_change(), [saved(&first, &[], &["The total is shown and in cents"])]);
}

#[gpui_kit::test]
async fn blank_rows_are_not_saved(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("add-criterion-c");
    assert!(ui.disabled("save-criteria"), "an empty row is no change");
    ui.click("save-criteria");
    ui.settle();
    assert!(ui.asked_to_change().is_empty());
}

#[gpui_kit::test]
async fn start_saves_unsaved_changes_first(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-2");
    ui.press("cmd-a");
    ui.input("The total is shown in cents");
    ui.click("start-plan");
    ui.settle();
    assert_eq!(
        ui.asked_to_change(),
        [
            saved(
                &["Each line has its total", "A zero price gives zero"],
                &[],
                &["The total is shown in cents"]
            ),
            start(),
        ],
        "the criteria are saved before the plan starts"
    );
}

#[gpui_kit::test]
async fn start_without_changes_only_starts(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("start-plan");
    ui.settle();
    assert_eq!(ui.asked_to_change(), [start()]);
}

#[gpui_kit::test]
async fn start_does_not_start_when_the_save_fails(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-0");
    ui.press("cmd-a");
    ui.input("Changed");
    *ui.link.error.lock() = Some("The plan is busy".into());
    ui.click("start-plan");
    ui.settle();
    assert_eq!(
        ui.asked_to_change(),
        [saved(&["Changed", "A zero price gives zero"], &[], &["The total is shown"])]
    );
    assert!(ui.sees("criteria-error"), "the reason is shown");
    assert!(ui.sees("criterion-0"), "what was typed is still there");
    assert_eq!(ui.typed_in("criterion-0"), "Changed");
}

#[gpui_kit::test]
async fn a_change_of_the_plan_does_not_overwrite_what_was_typed(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    ui.click("criterion-0");
    ui.press("cmd-a");
    ui.input("Typed by the user");
    let mut changed = with_criteria(PlanStatus::Draft);
    changed.spec.stages[0].criteria = vec!["Changed elsewhere".into()];
    ui.put(changed);
    assert!(ui.sees("criteria-stale"), "the user is told that the plan changed");
    assert_eq!(ui.typed_in("criterion-0"), "Typed by the user");
}

#[gpui_kit::test]
async fn a_change_of_the_plan_is_shown_when_nothing_was_typed(cx: &mut TestAppContext) {
    let mut ui = sheet(cx, with_criteria(PlanStatus::Draft)).await;
    let mut changed = with_criteria(PlanStatus::Draft);
    changed.spec.stages[0].criteria = vec!["Changed elsewhere".into()];
    ui.put(changed);
    assert!(!ui.sees("criteria-stale"));
    // The rows are made again, so they have new ids.
    assert_eq!(ui.typed_in("criterion-3"), "Changed elsewhere");
    assert!(!ui.sees("criterion-0") && !ui.sees("criterion-1"));
}

#[gpui_kit::test]
async fn a_stage_shows_what_checked_each_criterion(cx: &mut TestAppContext) {
    let mut plan = with_criteria(PlanStatus::Running);
    plan.stages[0].proofs = vec![Proof::Reviewed { basis: "src/round.rs".into() }, Proof::Unverified];
    let mut ui = sheet(cx, plan).await;
    ui.click("stage-a");
    let tab = ui.act(|window, _| window.find_by_label("Criteria 1/2").bounds().center());
    VisualTestContext::from_window(ui.window, ui.cx).simulate_click(tab, Modifiers::none());
    ui.settle();
    assert!(ui.sees("proof-a-1-reviewed"), "the first one is met");
    assert!(ui.sees("proof-a-2-unverified"), "the second one is not checked yet");
}

#[gpui_kit::test]
async fn the_end_shows_the_criteria_of_every_stage(cx: &mut TestAppContext) {
    let mut plan = with_criteria(PlanStatus::Running);
    plan.stages[2].proofs = vec![Proof::Unmet { why: "the total is missing".into() }];
    let mut ui = sheet(cx, plan).await;
    ui.click("plan-end");
    assert!(ui.sees("proof-c-1-unmet"), "the end has the criteria of the stage c, and that one is not met");
    assert!(ui.sees("proof-a-1-unverified") && ui.sees("proof-a-2-unverified"));
}
