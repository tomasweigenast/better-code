//! The queue, the approvals and the settings of what happens in between.

use bc_proto::{
    Before, CheckState, Dismissed, Flow, MessagesBy, NoteKind, ProjectConfig, Stage, StepKind, Task,
};

use super::*;
use crate::model::flow::tests::{check, file, flow, note, repo, task};

const DIFF: &str = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n one\n-two\n+three\n";

impl Ui<'_> {
    fn queue(&mut self, tasks: Vec<Task>) {
        self.link.change(Change::Queue { project: 1, tasks });
        self.settle();
    }

    fn flow(&mut self, flow: Flow) {
        self.link.change(Change::Flow(Box::new(flow)));
        self.settle();
    }

    fn show_workflow(&mut self) {
        let workspace = self.workspace.clone();
        self.act(|window, cx| workspace.update(cx, |w, cx| w.show_workflow(1, window, cx)));
    }
}

/// Its changes are in two repositories; one of the files was changed before.
fn approval() -> Flow {
    let api = repo("api", vec![file("a", Before::No), file("old", Before::Yes)]);
    let mut review = check("review", CheckState::Failed);
    review.findings = vec![note(1, NoteKind::Nit), note(2, NoteKind::Risk)];
    let repos = vec![api, repo("web", vec![file("b", Before::No)])];
    Flow { checks: vec![review], repos, ..flow("a", Stage::Approval) }
}

fn approve(revision: u64, commits: Value) -> Value {
    json!({
        "op": "approve", "origin": bc_proto::Origin::default(), "flow": "a", "revision": revision,
        "commits": commits,
    })
}

fn commit(repo: &str, message: &str, leave_out: &[&str]) -> Value {
    json!({ "root": format!("/work/{repo}"), "message": message, "leave_out": leave_out })
}

async fn reviewing(cx: &mut TestAppContext) -> Ui<'_> {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Waiting)]).await;
    ui.flow(approval());
    ui.click("inbox");
    ui.click("review-flow-a");
    assert_eq!(ui.tabs(), "inbox [review-a]");
    ui
}

#[gpui_kit::test]
async fn a_check_that_could_not_run_runs_again_from_where_it_waits(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Waiting)]).await;
    ui.flow(approval());
    ui.click("inbox");
    assert!(!ui.sees("check-again-flow-a"), "all its checks could run");

    let broken =
        |revision: u64| Flow { revision, checks: vec![check("review", CheckState::Error)], ..approval() };
    ui.flow(broken(8));
    let again = |revision: u64| {
        json!({
            "op": "decide_checks", "origin": bc_proto::Origin::default(), "flow": "a",
            "revision": revision, "how": "run",
        })
    };
    ui.click("check-again-flow-a");
    assert_eq!(ui.link.asked(), [again(8)]);
    assert!(ui.disabled("check-again-flow-a"), "one decision is enough");

    ui.flow(broken(9));
    ui.click("review-flow-a");
    ui.click("check-again-review");
    assert_eq!(ui.link.asked(), [again(9)]);

    // A core from before it does not know how.
    ui.flow(broken(10));
    ui.link.update(Update::Running { version: "0.9.0".into() });
    ui.settle();
    assert!(!ui.sees("check-again-review"));
}

#[gpui_kit::test]
async fn tasks_are_added_to_the_queue(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1), idle("b", 2)]).await;
    ui.click("tasks-1");
    ui.click("tasks-1");
    assert_eq!(ui.tabs(), "[tasks-1]");
    assert!(ui.disabled("add-task"));
    ui.click("new-task");
    ui.input("Fix it");
    ui.press("enter");
    ui.input("Soon");
    assert!(ui.link.asked().is_empty(), "enter is a new line");
    ui.press("cmd-enter");
    let add = |text: &str, session: Value| json!({ "op": "add_task", "project": 1, "text": text, "session": session });
    assert_eq!(ui.link.asked(), [add("Fix it\nSoon", json!(null))]);
    assert!(ui.disabled("add-task"), "the field is empty again");

    // Only the sessions of the project can take it.
    ui.click("new-task-taker");
    ui.choose(2);
    ui.click("new-task");
    ui.input("Then this");
    *ui.link.error.lock() = Some("Not now".into());
    ui.click("add-task");
    assert_eq!(ui.link.asked(), [add("Then this", json!("a"))]);
    assert!(!ui.disabled("add-task"), "what was written is still there");
}

#[gpui_kit::test]
async fn tasks_change_in_their_place(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.queue(vec![task(1, None), task(2, Some("a")), task(3, None)]);
    ui.click("tasks-1");
    ui.click("task-2");
    assert!(!ui.sees("save-task"));
    ui.press("enter");
    ui.press("cmd-a");
    ui.input("Do it better");
    // The rest of the queue can change meanwhile.
    ui.queue(vec![task(3, None), task(2, Some("a"))]);
    ui.press("cmd-enter");
    let update = |text: &str, session: Value| json!({ "op": "update_task", "task": 2, "text": text, "session": session });
    assert_eq!(ui.link.asked(), [update("Do it better", json!("a"))]);
    assert!(!ui.sees("save-task"));

    ui.click("task-2");
    ui.press("enter");
    ui.input("x");
    ui.press("escape");
    assert!(!ui.sees("save-task") && ui.link.asked().is_empty());

    ui.click("taker-2");
    ui.choose(1);
    assert_eq!(ui.link.asked(), [update("Do 2", json!(null))]);
}

#[gpui_kit::test]
async fn tasks_move_by_dragging_and_by_keys(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![idle("a", 1)]).await;
    ui.queue(vec![task(1, None), task(2, None), task(3, None)]);
    ui.click("tasks-1");
    let moved = |task: i64, to: usize| json!({ "op": "move_task", "task": task, "to": to });
    ui.act(|window, cx| window.drag_to("task-row-1", "task-row-3", cx));
    assert_eq!(ui.link.asked(), [moved(1, 2)]);
    ui.act(|window, cx| window.drag_to("task-row-3", "task-row-1", cx));
    assert_eq!(ui.link.asked(), [moved(3, 0)]);

    ui.click("task-2");
    ui.press("alt-up");
    ui.press("alt-down");
    assert_eq!(ui.link.asked(), [moved(2, 0), moved(2, 2)]);
    ui.click("task-1");
    ui.press("alt-up");
    assert!(ui.link.asked().is_empty(), "it is the first one");

    ui.press("backspace");
    assert!(ui.link.asked().is_empty(), "it asks first");
    ui.click("ok");
    assert_eq!(ui.link.asked(), [json!({ "op": "remove_task", "task": 1 })]);
}

#[gpui_kit::test]
async fn the_queue_starts_in_a_free_session_or_in_a_new_one(cx: &mut TestAppContext) {
    let sessions = vec![session("busy", 1, Activity::Working), idle("a", 1)];
    let mut ui = Ui::with(cx, sessions).await;
    ui.click("tasks-1");
    ui.queue(vec![task(1, None)]);
    let start = |session: &str| json!({ "op": "start_flow", "session": session, "start": "next" });
    ui.click("start-next");
    ui.choose(1);
    assert_eq!(ui.link.asked(), [start("a")]);
    ui.click("start-next");
    ui.choose(2);
    let asked = ui.link.asked();
    assert_eq!((&asked[0]["op"], &asked[0]["kind"]), (&json!("start_session"), &json!("claude")));
    assert_eq!(asked[1..], [start("new")]);
    assert_eq!(ui.tabs(), "[tasks-1]");
}

#[gpui_kit::test]
async fn a_session_that_stopped_waits_once_for_a_decision(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Waiting)]).await;
    ui.click("inbox");
    assert!(ui.sees("wait-a"));
    ui.flow(flow("a", Stage::Stopped));
    assert!(ui.sees("wait-flow-a") && !ui.sees("wait-a"));
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));

    let decide = |revision: u64, how: &str| {
        json!({
            "op": "decide_checks", "origin": bc_proto::Origin::default(), "flow": "a",
            "revision": revision, "how": how,
        })
    };
    *ui.link.error.lock() = Some("Not now".into());
    ui.click("run-checks-flow-a");
    assert_eq!(ui.link.asked(), [decide(7, "run")]);
    assert!(!ui.disabled("run-checks-flow-a"), "it can be tried again");
    *ui.link.error.lock() = None;
    ui.click("skip-checks-flow-a");
    assert_eq!(ui.link.asked(), [decide(7, "skip")]);
    assert!(ui.disabled("run-checks-flow-a"), "one decision is enough");

    // The same from the session.
    ui.flow(Flow { revision: 9, ..flow("a", Stage::Stopped) });
    ui.click("open-flow-a");
    ui.click("run-checks-bar");
    assert_eq!(ui.link.asked(), [decide(9, "run")]);
    ui.flow(flow("a", Stage::Checking));
    assert!(!ui.sees("run-checks-bar"));
    assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 0 waiting"));
}

#[gpui_kit::test]
async fn work_that_changed_after_it_finished_asks_about_its_checks(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Waiting)]).await;
    ui.click("inbox");
    ui.flow(flow("a", Stage::Stopped));
    assert!(!ui.sees("agent-checks-flow-a"), "it did not finish: there is nothing to decide");
    for (revision, button, how) in [
        (11, "run-checks-flow-a", "run"),
        (12, "agent-checks-flow-a", "agent"),
        (13, "skip-checks-flow-a", "skip"),
    ] {
        ui.flow(Flow { revision, ..flow("a", Stage::AskChecks) });
        assert_eq!(ui.label("inbox").as_deref(), Some("Inbox, 1 waiting"));
        ui.click(button);
        let asked = json!({
            "op": "decide_checks", "origin": bc_proto::Origin::default(), "flow": "a",
            "revision": revision, "how": how,
        });
        assert_eq!(ui.link.asked(), [asked]);
        assert!(ui.disabled("run-checks-flow-a") && ui.disabled("agent-checks-flow-a"));
    }
    // The same from the session.
    ui.flow(Flow { revision: 14, ..flow("a", Stage::AskChecks) });
    ui.click("open-flow-a");
    assert!(ui.sees("run-checks-bar") && ui.sees("agent-checks-bar") && ui.sees("skip-checks-bar"));
}

#[gpui_kit::test]
async fn approves_with_another_message_and_without_a_file(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    assert_eq!(ui.label("approve").as_deref(), Some("Commit in 2 repositories"));
    ui.click("message-web");
    ui.press("cmd-a");
    ui.input("mine");
    ui.click("commit-api-a");
    ui.click("commit-api-old");
    ui.click("approve");
    let commits = json!([commit("api", "fix(api): login", &["a"]), commit("web", "mine", &[])]);
    assert_eq!(ui.link.asked(), [approve(7, commits)]);
    assert!(ui.disabled("approve"));
    ui.flow(Flow { stage: Stage::Committing, revision: 8, ..approval() });
    assert_eq!(ui.tabs(), "inbox [review-a]");
    ui.link.change(Change::FlowClosed("a".into()));
    ui.settle();
    assert_eq!(ui.tabs(), "[inbox]");
}

#[gpui_kit::test]
async fn a_repository_can_be_left_out(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    ui.click("repo-web");
    assert_eq!(ui.label("approve").as_deref(), Some("Commit in api"));
    ui.click("message-api");
    ui.press("cmd-a");
    ui.press("backspace");
    assert!(ui.disabled("approve"), "a commit needs a message");
    ui.input("mine");
    ui.click("approve");
    assert_eq!(ui.link.asked(), [approve(7, json!([commit("api", "mine", &["old"])]))]);
}

#[gpui_kit::test]
async fn what_was_written_in_an_approval_survives(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    ui.click("message-api");
    ui.press("cmd-a");
    ui.input("mine");
    // Something else changes, and then the approval itself.
    ui.link.session(session("a", 1, Activity::Waiting));
    let mut next = approval();
    next.revision = 8;
    next.repos[1].message = "proposed later".into();
    ui.flow(next.clone());
    // Closing the tab loses nothing either.
    ui.press("cmd-w");
    ui.click("review-flow-a");
    assert!(!ui.sees("use-proposed-api"));
    *ui.link.error.lock() = Some("The files changed".into());
    ui.click("approve");
    let commits = json!([commit("api", "mine", &["old"]), commit("web", "proposed later", &[])]);
    assert_eq!(ui.link.asked(), [approve(8, commits)]);
    assert_eq!(ui.label("review-error").as_deref(), Some("The files changed"));
    assert!(!ui.disabled("approve"), "it can be tried again");

    // Another proposal does not replace it, but it is offered.
    *ui.link.error.lock() = None;
    next.revision = 9;
    next.repos[0].message = "a better one".into();
    ui.flow(next);
    ui.click("use-proposed-api");
    ui.click("approve");
    let commits = json!([commit("api", "a better one", &["old"]), commit("web", "proposed later", &[])]);
    assert_eq!(ui.link.asked(), [approve(9, commits)]);
}

#[gpui_kit::test]
async fn sends_the_work_back_with_a_comment(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    ui.click("reject");
    assert!(ui.disabled("send-back"));
    ui.input("Use the other table");
    // It is still there after looking at something else.
    ui.press("cmd-w");
    ui.click("review-flow-a");
    ui.click("send-back");
    let reject = json!({ "op": "reject", "flow": "a", "revision": 7, "feedback": "Use the other table" });
    assert_eq!(ui.link.asked(), [reject]);
    ui.flow(Flow { revision: 8, ..flow("a", Stage::Fixing) });
    assert_eq!(ui.tabs(), "[inbox]");
    // The next time there is something else to say.
    ui.flow(Flow { revision: 12, ..approval() });
    ui.click("review-flow-a");
    assert!(ui.sees("approve") && !ui.sees("send-back"));
}

#[gpui_kit::test]
async fn a_project_that_does_not_commit_only_approves(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    let config = ProjectConfig { commit: false, ..ProjectConfig::default() };
    ui.link.change(Change::Project(Project { config, ..project(1, "one", &["solo"]) }));
    ui.settle();
    assert_eq!(ui.label("approve").as_deref(), Some("Approve"));
    assert!(!ui.sees("commit-api-a") && !ui.sees("message-api") && ui.sees("file-api-a"));
    ui.click("approve");
    assert_eq!(ui.link.asked(), [approve(7, json!([]))]);
}

#[gpui_kit::test]
async fn shows_what_changed_in_a_file(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    *ui.link.diff.lock() = DIFF.into();
    let asked = json!({ "op": "diff", "flow": "a", "root": "/work/api", "path": "a" });
    ui.click("file-api-a");
    assert_eq!(ui.link.asked(), std::slice::from_ref(&asked));
    assert_eq!(ui.label("diff-pane").as_deref(), Some("Changes of a"));
    // The files may not be the same in another revision.
    ui.flow(Flow { revision: 8, ..approval() });
    assert_eq!(ui.link.asked(), [asked]);
    ui.click("close-diff");
    assert!(!ui.sees("diff-pane"));
    ui.click("file-api-a");
    let mut without = Flow { revision: 9, ..approval() };
    without.repos[0].files.remove(0);
    ui.flow(without);
    assert!(!ui.sees("diff-pane"));
}

#[gpui_kit::test]
async fn an_approval_is_notified_once(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![session("a", 1, Activity::Working), idle("b", 1)]).await;
    ui.act(|window, _| window.activate_window());
    ui.click("session-b");
    ui.flow(flow("a", Stage::Checking));
    ui.link.session(session("a", 1, Activity::Waiting));
    ui.settle();
    let shown = |ui: &mut Ui| ui.cx.shown_system_notifications().len();
    assert_eq!(shown(&mut ui), 0, "the checks go on without the user");
    ui.flow(approval());
    assert_eq!(shown(&mut ui), 1);
    ui.cx.update(|cx| Workspace::show_notified("flow-a".into(), cx));
    ui.settle();
    assert_eq!(ui.tabs(), "b [review-a]");
}

#[gpui_kit::test]
async fn the_tabs_of_the_workflow_are_restored(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    {
        let mut ui = Ui::new(cx, link.clone()).await;
        ui.snapshot(vec![idle("a", 1), idle("b", 1)]);
        ui.flow(approval());
        ui.flow(Flow { id: "b".into(), session: Some("b".into()), ..approval() });
        ui.click("tasks-1");
        ui.click("review-a");
        ui.click("tasks-1");
        ui.click("review-b");
        ui.wait(1000);
        assert_eq!(ui.tabs(), "tasks-1 [review-b] review-a");
    }
    // The second approval was decided meanwhile.
    let (projects, sessions) = (vec![project(1, "one", &["solo"])], vec![idle("a", 1), idle("b", 1)]);
    let flows = vec![approval()];
    *link.early.lock() = Some(Snapshot { projects, sessions, flows, ..Snapshot::default() });
    let mut ui = Ui::new(cx, link).await;
    assert!(["[tasks-1] review-a", "tasks-1 [review-a]"].contains(&ui.tabs().as_str()));
}

/// The settings that the core was asked to save.
fn saved(ui: &Ui) -> Vec<ProjectConfig> {
    let config = |request: Value| {
        assert_eq!((&request["op"], &request["project"]), (&json!("set_config"), &json!(1)));
        assert_eq!(request["origin"], json!(bc_proto::Origin::default()));
        serde_json::from_value(request["config"].clone()).unwrap()
    };
    ui.link.asked().into_iter().map(config).collect()
}

#[gpui_kit::test]
async fn every_change_of_the_settings_saves_them_all(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.show_workflow();
    assert_eq!(ui.tabs(), "[settings]");
    ui.click("auto-approve-1");
    let mut config = ProjectConfig { auto_approve: true, ..ProjectConfig::default() };
    assert_eq!(saved(&ui), [config.clone()]);
    // Never, once, twice…
    ui.click("max-rounds-1");
    ui.choose(2);
    config.max_rounds = 1;
    assert_eq!(saved(&ui), [config.clone()]);

    ui.click("step-menu-tests");
    ui.press("up");
    ui.press("enter");
    let tests = config.checks.pop();
    assert_eq!(saved(&ui), [config.clone()]);
    assert_ne!(tests, None);

    *ui.link.error.lock() = Some("Not now".into());
    ui.click("auto-approve-1");
    assert_eq!(saved(&ui).len(), 1);
    assert_eq!(ui.act(|window, cx| window.notifications(cx).len()), 1);
    let shown = ui.cx.read(|cx| Core::global(cx).read(cx).config(1).cloned());
    assert_eq!(shown, Some(config), "what was refused is not shown");
}

#[gpui_kit::test]
async fn quick_changes_of_the_settings_are_not_lost(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.act(|_, cx| {
        drop(Core::configure(1, |config| config.auto_approve = true, cx));
        drop(Core::configure(1, |config| config.next = false, cx));
        drop(Core::configure(1, |config| config.clear = false, cx));
    });
    let last = ProjectConfig { auto_approve: true, next: false, clear: false, ..ProjectConfig::default() };
    assert_eq!(saved(&ui).last(), Some(&last));
    let shown = ui.cx.read(|cx| Core::global(cx).read(cx).config(1).cloned());
    assert_eq!(shown, Some(last));
}

#[gpui_kit::test]
async fn a_check_is_added_and_what_is_wrong_is_said_there(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.show_workflow();
    ui.click("add-check-1");
    ui.choose(3);
    assert_eq!(ui.value("step-name").as_deref(), Some("check"));
    assert!(ui.disabled("save-step"), "it has no prompt");
    ui.click("step-prompt");
    ui.input("Run the linter");
    ui.click("step-edits");
    ui.click("step-agent");
    ui.choose(3);
    *ui.link.error.lock() = Some("two checks are called \"check\"".into());
    ui.click("save-step");
    assert_eq!(ui.label("step-error").as_deref(), Some("two checks are called \"check\""));
    assert_eq!(saved(&ui).len(), 1);

    *ui.link.error.lock() = None;
    ui.click("save-step");
    assert!(!ui.sees("save-step") && ui.sees("step-check"));
    let config = saved(&ui).remove(0);
    let step = &config.checks[2][0];
    assert_eq!((step.kind, step.prompt.as_str(), step.edits), (StepKind::Custom, "Run the linter", true));
    assert_eq!(step.choice.backend.as_deref(), Some("codex"));
}

#[gpui_kit::test]
async fn who_writes_the_commit_messages_is_chosen(cx: &mut TestAppContext) {
    let mut ui = Ui::with(cx, vec![]).await;
    ui.show_workflow();
    let down = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-300.)));
    ui.act(|window, cx| window.scroll("commit-1", down, cx));
    ui.click("messages-agent");
    ui.choose(3);
    let config = saved(&ui).remove(0);
    assert_eq!(config.writer.backend.as_deref(), Some("codex"));
    assert_eq!(config.checks, ProjectConfig::default().checks, "it is not the one of a check");
    ui.click("messages-session-1");
    assert_eq!(saved(&ui).remove(0).messages, MessagesBy::Session);
    assert!(!ui.sees("messages-agent"), "there is no agent to choose");
    ui.click("messages-agent-1");
    assert!(ui.sees("messages-agent"));
    ui.click("commit-1");
    assert!(ui.disabled("messages-user-1") && !ui.sees("messages-agent"));
}

#[gpui_kit::test]
async fn an_approval_shows_the_risks_that_the_agent_dismissed(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    assert!(!ui.sees("dismissed-R1a2b3c"));
    let risk =
        Dismissed { id: "R1a2b3c".into(), title: "web/b:3 it leaks".into(), reason: "`c` frees it".into() };
    ui.flow(Flow { revision: 8, dismissed: vec![risk], ..approval() });
    let label = ui.label("dismissed-R1a2b3c");
    assert_eq!(label.as_deref(), Some("Dismissed risk: web/b:3 it leaks. c frees it"));
    assert!(!ui.disabled("approve"), "it is not in the way");
}

#[gpui_kit::test]
async fn an_approval_says_what_the_checks_left_out(cx: &mut TestAppContext) {
    let mut ui = reviewing(cx).await;
    assert!(!ui.sees("unread-review") && !ui.sees("denied-review"));
    let mut flow = Flow { revision: 8, ..approval() };
    flow.checks[0].unread = vec!["web/b".into()];
    flow.checks[0].denied = vec!["Bash: make".into()];
    ui.flow(flow);
    assert_eq!(ui.label("unread-review").as_deref(), Some("Did not look at: web/b"));
    assert_eq!(ui.label("denied-review").as_deref(), Some("Was not allowed to do: Bash: make"));
    ui.scroll_until_drawn("review-body", "file-web-b");
    assert_eq!(ui.label("file-web-b").as_deref(), Some("b, Modified, not reviewed"));
    assert_eq!(ui.label("file-api-a").as_deref(), Some("a, Modified"));
}
