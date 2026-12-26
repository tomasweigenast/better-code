//! Plans: what waits, the graph, a stage and the end.

use std::cell::Cell;
use std::rc::Rc;

use bc_proto::{
    AgentStatus, Before, CheckState, FinishKind, Kept, Plan, PlanRef, PlanStatus, ProjectConfig, Stage,
    StageStatus, StepState,
};

use super::*;
use crate::model::flow::tests::{check, file, repo};
use crate::model::plan::tests::{plan, running, stage_flow};
use crate::model::tests::{agent, question};
use crate::plan_panel::PlanPanel;

impl Ui<'_> {
    fn plan(&mut self, plan: Plan) {
        self.link.change(Change::Plan(Box::new(plan)));
        self.settle();
    }

    /// What was asked, without what the views read by themselves.
    fn did(&mut self) -> Vec<Value> {
        let reads = ["plan_agents", "stage_changes", "stage_diff"];
        let mut asked = self.link.asked();
        asked.retain(|request| !reads.contains(&request["op"].as_str().unwrap_or_default()));
        asked
    }
}

/// With `a` done and the others as they are.
async fn seeing(cx: &mut TestAppContext, plan: Plan) -> Ui<'_> {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.plan(plan);
    ui.click("plan-m");
    assert_eq!(ui.tabs(), "[plan-m]");
    ui
}

fn asks(op: &str, stage: Value) -> Value {
    json!({ "op": op, "origin": bc_proto::Origin::default(), "plan": "m", "stage": stage })
}

fn start() -> Value {
    json!({ "op": "start_plan", "origin": bc_proto::Origin::default(), "plan": "m" })
}

#[gpui_kit::test]
async fn a_plan_that_was_sent_waits_for_its_start(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.click("inbox");
    ui.plan(plan("m", PlanStatus::Draft));
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    *ui.link.error.lock() = Some("Not now".into());
    ui.click("go-on-plan-m");
    assert_eq!(ui.did(), [start()]);
    assert!(!ui.disabled("go-on-plan-m"), "it can be tried again");
    *ui.link.error.lock() = None;
    ui.click("go-on-plan-m");
    assert_eq!(ui.did(), [start()]);
    assert!(ui.disabled("go-on-plan-m"), "once is enough");

    ui.click("open-plan-m");
    assert_eq!(ui.tabs(), "inbox [plan-m]");
    // The error is over the button for a while.
    ui.wait(10_000);
    ui.click("start-plan");
    assert_eq!(ui.did(), [start()]);
    ui.plan(running("m", [StageStatus::Running, StageStatus::Pending, StageStatus::Pending]));
    assert!(!ui.sees("start-plan"));
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 0 waiting"));
    ui.plan(plan("m", PlanStatus::Stopped));
    ui.click("start-plan");
    assert_eq!(ui.did(), [start()]);
}

#[gpui_kit::test]
async fn the_graph_goes_with_the_mouse_and_with_the_keys(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Done, Running, Pending])).await;
    assert_eq!(
        ui.label("stage-a").as_deref(),
        Some("Stage a, Done, branch wip/a, by claude · default model"),
    );
    assert_eq!(
        ui.label("stage-c").as_deref(),
        Some(
            "Stage c, After Stage b, branch wip/c, by claude · default model, check review, pending, claude · default model, check tests, pending, claude · default model"
        ),
    );
    assert!(!ui.sees("plan-detail"));
    ui.click("stage-a");
    assert!(ui.sees("plan-detail"));
    ui.press("down");
    assert!(ui.act(|window, _| window.find("stage-b").focused() == Some(true)), "b is under a");
    ui.press("down");
    ui.press("down");
    assert!(ui.sees("end-repo-api"), "the end is the last one");
    ui.click("close-detail");
    assert!(!ui.sees("plan-detail"));
    assert!(
        ui.act(|window, _| window.find("plan-end").focused() == Some(true)),
        "it goes back to where it was"
    );
}

#[gpui_kit::test]
async fn a_stage_that_failed_is_tried_again(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut failed = running("m", [Done, Failed, Blocked]);
    failed.stages[1].error = Some("The tests fail".into());
    let mut ui = seeing(cx, failed).await;
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    ui.click("inbox");
    // It goes to the only one that failed.
    ui.click("open-plan-m");
    assert_eq!(ui.label("stage-error").as_deref(), Some("The tests fail"));
    ui.click("retry-stage");
    assert_eq!(ui.did(), [asks("retry_plan", json!("b"))]);
    ui.click("inbox");
    ui.click("go-on-plan-m");
    assert_eq!(ui.did(), [asks("retry_plan", json!("b"))]);
    // Of several, the user chooses.
    let mut both = running("m", [Failed, Failed, Blocked]);
    both.stages[0].ended_at = Some(20);
    ui.plan(both);
    assert!(!ui.sees("go-on-plan-m") && ui.sees("open-plan-m"));
}

#[gpui_kit::test]
async fn a_stage_is_stopped_or_handed_over(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    ui.click("stage-a");
    ui.click("switch-stage");
    ui.choose(3);
    let to =
        json!({ "executor": "headless", "agent": { "backend": "codex", "model": null, "effort": null } });
    let mut switch = asks("switch_stage", json!("a"));
    switch["to"] = to;
    assert_eq!(ui.did(), [switch]);

    ui.click("stage-menu");
    ui.choose(2);
    assert!(ui.did().is_empty(), "it asks first");
    ui.click("ok");
    assert_eq!(ui.did(), [asks("cancel_plan", json!("a"))]);
    ui.click("plan-menu");
    ui.choose(1);
    ui.click("ok");
    assert_eq!(ui.did(), [asks("cancel_plan", json!(null))]);
}

#[gpui_kit::test]
async fn a_stage_waits_for_approval_like_a_session(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    let mut flow = stage_flow("m", "a", Stage::Approval);
    flow.checks = vec![check("review", CheckState::Passed)];
    flow.repos = vec![repo("api", vec![file("a", Before::No)])];
    ui.link.change(Change::Flow(Box::new(flow)));
    ui.settle();
    assert_eq!(
        ui.label("stage-a").as_deref(),
        Some(
            "Stage a, To approve, branch wip/a, by claude · default model, check review, passed, claude · default model"
        ),
    );
    ui.click("inbox");
    assert!(ui.sees("wait-flow-m/a"));
    ui.click("open-flow-m/a");
    assert!(ui.sees("plan-detail"), "it goes to the stage");
    ui.click("review-stage");
    assert!(ui.tabs().contains("[review-m/a]"));
    ui.click("approve");
    let asked = ui.did();
    assert_eq!((&asked[0]["op"], &asked[0]["flow"]), (&json!("approve"), &json!("m/a")));
    ui.click("review-open");
    assert!(ui.tabs().contains("[plan-m]"));
}

#[gpui_kit::test]
async fn who_worked_on_a_stage_can_be_read(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = Ui::with(cx, vec![]).await;
    let of = Some(PlanRef::stage("m", "a"));
    let past = Agent { plan: of.clone(), ..agent("x", None, AgentStatus::Done) };
    let last = Agent { plan: of.clone(), role: "implement".into(), ..agent("y", None, AgentStatus::Done) };
    *ui.link.agents.lock() = vec![past, last];
    ui.plan(running("m", [Done, Pending, Pending]));
    ui.click("plan-m");
    ui.click("stage-a");
    ui.act(|window, cx| window.click(ElementId::Integer(2), cx));
    assert!(ui.sees("agent-row-x") && ui.sees("agent-row-y"));
    let watched = |ui: &Ui| ui.link.watched.lock().iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    assert_eq!(watched(&ui), ["y"], "the last one");
    ui.click("agent-row-x");
    assert_eq!(watched(&ui), ["y", "x"]);
    // What changes elsewhere does not take it away.
    ui.plan(running("m", [Done, Running, Pending]));
    assert_eq!(watched(&ui), ["y", "x"]);
}

#[gpui_kit::test]
async fn what_a_stage_changed_can_be_read(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut done = running("m", [Done, Pending, Pending]);
    done.stages[0].repos = vec![bc_proto::StageRepo {
        root: "/work/web".into(),
        name: "web".into(),
        worktree: "/tmp/web".into(),
        declared: true,
        start: None,
        since: None,
        tip: None,
        commits: vec![],
    }];
    let mut ui = seeing(cx, done).await;
    *ui.link.changes.lock() = vec![repo("web", vec![file("cart.ts", Before::No)])];
    ui.click("stage-a");
    ui.link.asked();
    ui.act(|window, cx| window.click(ElementId::Integer(3), cx));
    let changes = json!({ "op": "stage_changes", "plan": "m", "stage": "a" });
    assert_eq!(ui.link.asked(), [changes]);
    ui.click("changed-web-cart.ts");
    let diff = json!({ "op": "stage_diff", "plan": "m", "stage": "a", "repo": "web", "path": "cart.ts" });
    assert_eq!(ui.link.asked(), [diff]);
    ui.click("close-diff");
    assert!(ui.sees("changed-web-cart.ts") && ui.sees("plan-detail"));
    ui.click("changed-web-cart.ts");
    ui.press("escape");
    assert!(ui.sees("changed-web-cart.ts") && ui.sees("plan-detail"), "only the file closes");
    ui.press("escape");
    assert!(!ui.sees("plan-detail"));
}

#[gpui_kit::test]
async fn a_stage_that_does_not_run_is_edited(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = Ui::with(cx, vec![]).await;
    let mut two = running("m", [Done, Pending, Pending]);
    two.project = 2;
    ui.plan(two);
    ui.click("plan-m");
    ui.click("stage-a");
    assert!(!ui.sees("edit-stage"), "it is done");
    ui.click("stage-b");
    ui.click("edit-stage");
    assert!(ui.sees("after-a") && !ui.sees("after-c"), "c waits for b");
    ui.press("cmd-a");
    ui.input("Another name");
    ui.click("folder-web");
    ui.click("executor-headless");
    let down = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.)));
    ui.act(|window, cx| window.scroll("folder-web", down, cx));
    ui.click("done-ask");
    ui.click("own-checks");

    // What was written waits for the user to come back.
    ui.click("stage-c");
    ui.click("stage-b");
    assert_eq!(ui.value("stage-title").as_deref(), Some("Another name"));

    *ui.link.error.lock() = Some("Not like that".into());
    ui.click("save-stage");
    assert_eq!(ui.label("stage-form-error").as_deref(), Some("Not like that"));
    *ui.link.error.lock() = None;
    ui.did();
    ui.click("save-stage");
    let asked = ui.did();
    let stage = &asked[0]["stage"];
    assert_eq!((&asked[0]["op"], &stage["id"]), (&json!("edit_stage"), &json!("b")));
    assert_eq!((&stage["title"], &stage["prompt"]), (&json!("Another name"), &json!("Do b")));
    assert_eq!(stage["folders"], json!(["api", "web"]), "the primary one was the usual one");
    assert_eq!(
        (&stage["options"]["executor"], &stage["options"]["on_done"]),
        (&json!("headless"), &json!("ask"))
    );
    assert_eq!(stage["options"]["checks"].as_array().map(Vec::len), Some(2));
    assert!(!ui.sees("save-stage"));
    ui.press("escape");
    assert!(!ui.sees("plan-detail"), "the keys still arrive");
}

#[gpui_kit::test]
async fn how_a_plan_runs_changes_at_once(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    ui.click("plan-about");
    ui.click("finish-pr");
    let settings = |ui: &mut Ui| ui.did().pop().unwrap()["settings"].clone();
    assert_eq!(
        settings(&mut ui)["finish"],
        json!(["commit", "merge", "tests", "integrate", "push", "pr", "clean"])
    );
    ui.click("max-parallel");
    ui.choose(1);
    assert_eq!(settings(&mut ui)["max_parallel"], 1);
    ui.press("escape");
    ui.plan(plan("m", PlanStatus::Closing));
    ui.click("plan-about");
    if !ui.sees("finish-pr") {
        ui.click("plan-about");
    }
    assert!(ui.disabled("finish-pr"), "the end already runs");
}

#[gpui_kit::test]
async fn the_wait_for_ok_of_the_plan_is_its_default(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    ui.click("plan-about");
    ui.click("wait-for-ok");
    let settings = ui.did().pop().unwrap()["settings"].clone();
    assert_eq!(settings["defaults"]["on_done"], json!("ask"));
}

#[gpui_kit::test]
async fn the_end_is_seen_in_each_repository(cx: &mut TestAppContext) {
    let mut closing = plan("m", PlanStatus::Closing);
    closing.finish[0].state = StepState::Done;
    closing.finish[2].state = StepState::Failed;
    closing.finish[2].detail = Some("Nothing moved".into());
    closing.repos[0].result = Some("abc".into());
    closing.repos[1].problem = Some("web has changes".into());
    let mut ui = seeing(cx, closing.clone()).await;
    ui.click("plan-end");
    assert_eq!(closing.finish[2].kind, FinishKind::Integrate);
    assert_eq!(ui.label("step-detail-Move the branches").as_deref(), Some("Nothing moved"));
    assert_eq!(ui.label("end-repo-api").as_deref(), Some("api: Merged; main has not moved"));
    assert_eq!(ui.label("end-problem-web").as_deref(), Some("web has changes"));
    ui.click("retry-end");
    assert_eq!(ui.did(), [asks("retry_plan", json!(null))]);

    closing.status = PlanStatus::Done;
    closing.repos.iter_mut().for_each(|repo| (repo.integrated, repo.problem) = (true, None));
    ui.plan(closing);
    assert_eq!(ui.label("end-repo-web").as_deref(), Some("web: main has the work"));
}

#[gpui_kit::test]
async fn what_is_nowhere_else_is_only_deleted_on_purpose(cx: &mut TestAppContext) {
    let mut ui = seeing(cx, plan("m", PlanStatus::Done)).await;
    let kept =
        Kept { repo: "api".into(), branch: "wip/m-a".into(), commit: Some("abc".into()), worktree: None };
    ui.link.cleaned.lock().kept = vec![kept];
    let clean = |force: bool| json!({ "op": "clean_plan", "origin": bc_proto::Origin::default(), "plan": "m", "force": force });
    ui.click("plan-menu");
    ui.choose(1);
    ui.click("ok");
    assert_eq!(ui.did(), [clean(false)]);
    assert!(ui.sees("cleaned"), "it says what stayed");
    ui.click("ok");
    assert_eq!(ui.did(), [clean(true)]);
    assert!(ui.sees("cleaned"), "it says what is gone");
    ui.click("ok");
    assert!(!ui.sees("cleaned") && ui.did().is_empty());
}

#[gpui_kit::test]
async fn the_work_of_a_plan_is_under_it(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut inside = session("s", 1, Activity::Working);
    inside.plan = Some(PlanRef::stage("m", "a"));
    let mut over = Session { status: SessionStatus::Ended { code: 0 }, ..inside.clone() };
    over.id = "old".into();
    let mut ui = Ui::with(cx, vec![inside, over]).await;
    assert!(ui.sees("session-old"), "nobody has its plan");
    ui.plan(running("m", [Running, Pending, Pending]));
    assert!(ui.sees("session-s") && !ui.sees("session-old"));
    let ended = |id: &str, at: i64| Plan { ended_at: Some(at), ..plan(id, PlanStatus::Done) };
    ui.plan(ended("first", 1));
    assert!(ui.sees("plan-first"));
    ui.plan(ended("second", 2));
    assert!(ui.sees("plan-second") && !ui.sees("plan-first"), "only the last one");
    ui.click("past-plans-1");
    ui.choose(1);
    assert_eq!(ui.tabs(), "[plan-first]");

    ui.link.change(Change::PlanRemoved("first".into()));
    ui.settle();
    assert_eq!(ui.tabs(), "");
}

#[gpui_kit::test]
async fn a_command_in_the_background_is_seen_and_can_be_stopped(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Working)]).await;
    let command = |tool: &str, command: &str| bc_proto::BackgroundCommand {
        tool: Some(tool.into()),
        command: command.into(),
        since: 0,
    };
    let working = Agent { doing: Some("Bash: ls".into()), ..agent("x", None, AgentStatus::Running) };
    let waiting = Agent {
        background: vec![command("t1", "grep -r a"), command("t2", "sleep 9")],
        waits: true,
        ..working.clone()
    };
    ui.link.change(Change::Agent(Box::new(waiting)));
    ui.settle();
    assert!(ui.label("agent-x").unwrap().ends_with("Waiting for a background command"));
    ui.click("agent-x");
    ui.link.asked();
    ui.click("stop-background-1");
    let asked = ui.link.asked();
    assert_eq!((&asked[0]["agent"], &asked[0]["tool"]), (&json!("x"), &json!("t2")));
    ui.link.change(Change::Agent(Box::new(working)));
    ui.settle();
    assert!(!ui.sees("stop-background-0"));
    assert!(ui.label("agent-x").unwrap().ends_with("Working"));
}

#[gpui_kit::test]
async fn an_agent_that_asks_is_seen_waiting(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    let merge = Agent { plan: Some(PlanRef::stage("m", "a")), ..agent("x", None, AgentStatus::Running) };
    ui.link.change(Change::Agent(Box::new(merge)));
    ui.settle();
    assert!(ui.label("agent-x").unwrap().ends_with("Working"));
    ui.link.change(Change::Question(question(1, None, Some("x"))));
    ui.settle();
    assert!(!ui.label("agent-x").unwrap().ends_with("Working"));
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
    ui.click("inbox");
    assert!(ui.sees("wait-question-1"));
}

/// A plan whose first stage has this prompt, open in that stage.
async fn seeing_prompt(cx: &mut TestAppContext, prompt: String) -> Ui<'_> {
    use StageStatus::*;
    let mut plan = running("m", [Running, Pending, Pending]);
    plan.project = 2;
    plan.spec.stages[0].prompt = prompt;
    let mut ui = seeing(cx, plan).await;
    ui.click("stage-a");
    ui
}

fn long_prompt() -> String {
    let lines: String = (1..=400).map(|n| format!("Paragraph {n} of the prompt.\n\n")).collect();
    format!("{lines}THE END OF THE PROMPT")
}

impl Ui<'_> {
    /// How many of the painted texts have this one inside.
    fn painted(&mut self, wanted: &str) -> usize {
        self.act(|window, _| {
            let texts = gpui_kit::base::test_support::texts(window);
            texts.iter().filter(|text| text.text().contains(wanted)).count()
        })
    }

    /// Where a painted text starts.
    fn place(&mut self, wanted: &str) -> gpui_kit::Pixels {
        self.act(|window, _| {
            let texts = gpui_kit::base::test_support::texts(window);
            let text = texts.iter().find(|text| text.text().contains(wanted)).expect(wanted);
            text.bounds().top()
        })
    }

    fn scroll_over(&mut self, id: &'static str, down: f32) {
        let delta = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-down)));
        self.act(|window, cx| window.scroll(id, delta, cx));
        self.settle();
    }
}

#[gpui_kit::test]
async fn the_facts_and_a_long_prompt_scroll_as_one_page(cx: &mut TestAppContext) {
    let mut ui = seeing_prompt(cx, long_prompt()).await;
    assert!(ui.sees("switch-stage"));
    let (page, window_height) =
        ui.act(|window, _| (window.find("stage-task").bounds(), window.viewport_size().height));
    assert!(page.bottom() <= window_height, "the page ends in the window");
    assert_eq!(ui.painted("bc-head"), 0, "how the head is written is not seen");

    // Only what is in view is painted, not the 400 paragraphs.
    let painted = ui.painted("Paragraph");
    assert!((1..50).contains(&painted), "{painted} paragraphs are laid out");

    ui.scroll_over("stage-task", 100_000.);
    assert_eq!(ui.painted("THE END OF THE PROMPT"), 1, "the end is in view after scrolling");
    assert!(!ui.sees("switch-stage"), "the facts went away with the scroll");
}

#[gpui_kit::test]
async fn the_wheel_over_the_facts_scrolls_the_prompt(cx: &mut TestAppContext) {
    let mut ui = seeing_prompt(cx, long_prompt()).await;
    let before = ui.place("Paragraph 5 of");
    ui.scroll_over("switch-stage", 40.);
    assert_eq!(before - ui.place("Paragraph 5 of"), px(40.));
}

#[gpui_kit::test]
async fn a_prompt_goes_right_below_the_facts(cx: &mut TestAppContext) {
    let mut ui = seeing_prompt(cx, "Do it well.".into()).await;
    let facts = ui.act(|window, _| window.find("stage-facts").bounds());
    assert!(facts.size.height < px(300.), "the facts take only what they need: {:?}", facts.size.height);
    let gap = ui.place("Do it well.") - facts.bottom();
    assert!(gap >= px(0.) && gap < px(16.), "{gap:?} from the facts to the text");
}

#[gpui_kit::test]
async fn the_facts_above_a_prompt_are_live(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing_prompt(cx, long_prompt()).await;
    let mut plan = running("m", [Failed, Pending, Pending]);
    plan.project = 2;
    plan.spec.stages[0].prompt = long_prompt();
    plan.stages[0].error = Some("The disk is full".into());
    ui.plan(plan);
    assert!(ui.sees("stage-error"));
    // Its menus work from inside the list.
    ui.click("switch-stage");
    ui.choose(1);
    assert_eq!(ui.did().last().unwrap()["op"], "switch_stage");
}

#[gpui_kit::test]
async fn the_whole_prompt_can_be_selected_and_copied(cx: &mut TestAppContext) {
    let mut ui = seeing_prompt(cx, long_prompt()).await;
    ui.act(|window, cx| window.click(ElementId::from("stage-task"), cx));
    ui.act(|window, cx| window.dispatch_action(Box::new(gpui_kit::base::input::SelectAll), cx));
    ui.settle();
    let copied = ui.act(gpui_kit::base::TextSelection::selected_text);
    let wanted = long_prompt().replace("\n\n", "\n");
    assert!(copied.trim() == wanted, "not only the prompt: {:.200}", copied);
}

impl Ui<'_> {
    /// How many times the graph and the stage beside it were drawn. It draws nothing.
    fn draws(&mut self) -> (usize, usize) {
        let workspace = self.workspace.clone();
        self.cx.update(|cx| {
            let current = workspace.read(cx).current(cx).unwrap();
            let panel = workspace.read(cx).panel::<PlanPanel>(current, cx).unwrap();
            let (graph, stage) = (panel.read(cx).graph_view(), panel.read(cx).stage_view());
            (graph.read(cx).draws, stage.map_or(0, |stage| stage.read(cx).draws))
        })
    }

    /// Turns the wheel once and draws the frame that comes after it, with what
    /// is reused of the last one. The other helpers draw everything again.
    fn wheel(&mut self, id: &'static str, down: f32) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                let wheel = gpui_kit::ScrollEvent {
                    position: window.find(id).bounds().center(),
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-down))),
                    ..Default::default()
                };
                window.dispatch_event(gpui_kit::InputEvent::to_platform_input(wheel), cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
        self.cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn a_scroll_draws_only_what_moves(cx: &mut TestAppContext) {
    let mut ui = seeing_prompt(cx, long_prompt()).await;
    // Small, so that there is graph to scroll too.
    ui.cx.simulate_window_resize(ui.window, gpui_kit::size(px(1100.), px(320.)));
    ui.settle();
    // The first one ends what `settle` left to draw.
    ui.wheel("stage-task", 60.);
    let (graph, stage) = ui.draws();
    for _ in 0..5 {
        ui.wheel("stage-task", 60.);
    }
    let after = ui.draws();
    assert_eq!(after.0, graph, "the graph does not move with the prompt");
    assert!(after.1 > stage, "the prompt moved");

    let (graph, stage) = ui.draws();
    for _ in 0..5 {
        ui.wheel("plan-graph", 20.);
    }
    let after = ui.draws();
    assert!(after.0 > graph, "the graph moved");
    assert_eq!(after.1, stage, "the stage does not move with the graph");
}

#[gpui_kit::test]
async fn the_graph_beside_a_stage_shows_what_happens(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    ui.click("stage-a");
    let before = ui.label("stage-a");
    ui.plan(running("m", [Done, Running, Pending]));
    assert_ne!(ui.label("stage-a"), before, "its card says that it is done");
    ui.click("stage-b");
    let is_shown =
        |ui: &mut Ui, id: &'static str| ui.act(|window, _| window.find(id).selected() == Some(true));
    assert!(is_shown(&mut ui, "stage-b") && !is_shown(&mut ui, "stage-a"));
    ui.click("close-detail");
    assert!(!is_shown(&mut ui, "stage-b"));
}

#[gpui_kit::test]
async fn only_what_a_stage_shows_draws_it_again(cx: &mut TestAppContext) {
    use StageStatus::*;
    let mut ui = seeing(cx, running("m", [Running, Pending, Pending])).await;
    ui.click("stage-a");
    let workspace = ui.workspace.clone();
    let drawn = Rc::new(Cell::new((0, 0)));
    let _observed = ui.act(|_, cx| {
        let current = workspace.read(cx).current(cx).unwrap();
        let panel = workspace.read(cx).panel::<PlanPanel>(current, cx).unwrap();
        let stage = panel.read(cx).stage_view().unwrap();
        let (of_panel, of_stage) = (drawn.clone(), drawn.clone());
        [
            cx.observe(&panel, move |_, _| of_panel.update(|(panel, stage)| (panel + 1, stage))),
            cx.observe(&stage, move |_, _| of_stage.update(|(panel, stage)| (panel, stage + 1))),
        ]
    });
    let since = |ui: &mut Ui| {
        ui.settle();
        drawn.take()
    };
    since(&mut ui);

    // The work of others, which the core tells several times a second.
    let mut other = agent("other", None, AgentStatus::Running);
    for doing in ["Read: a.rs", "Edit: b.rs"] {
        other.doing = Some(doing.into());
        ui.link.change(Change::Agent(Box::new(other.clone())));
        assert_eq!(since(&mut ui), (0, 0), "{doing}");
    }
    ui.plan(plan("another", PlanStatus::Draft));
    assert_eq!(since(&mut ui), (0, 0), "another plan");

    // Who works on it is shown in both.
    let mut own = agent("own", None, AgentStatus::Running);
    own.plan = Some(PlanRef::stage("m", "a"));
    own.usage.cost = Some(bc_proto::Usd(1_500_000_000));
    ui.link.change(Change::Agent(Box::new(own.clone())));
    let (panel, stage) = since(&mut ui);
    assert!(panel > 0 && stage > 0, "what it has used is in both: {panel}, {stage}");
    // What it does is only in the stage.
    own.doing = Some("Edit: c.rs".into());
    ui.link.change(Change::Agent(Box::new(own)));
    let (panel, stage) = since(&mut ui);
    assert!(panel == 0 && stage > 0, "{panel}, {stage}");

    // The checks of a stage come from the settings of its project.
    let config = ProjectConfig { checks: vec![], ..ProjectConfig::default() };
    ui.link.change(Change::Project(Project { config, ..project(1, "one", &["solo"]) }));
    let (panel, stage) = since(&mut ui);
    assert!(panel > 0 && stage > 0, "{panel}, {stage}");
}
