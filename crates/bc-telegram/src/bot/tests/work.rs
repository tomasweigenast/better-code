//! Work that waits for a decision, the screen of a session and the commands.

use bc_proto::{Agent, AgentStatus, ChecksDecision, Flow, Plan, StallReason};
use serde_json::json;

use super::super::data::{Choice, Verb};
use super::*;
use crate::Command;

fn flow(revision: u64) -> Flow {
    let file = |path: &str, before: &str| json!({ "path": path, "change": "modified", "lines": { "added": 3, "removed": 1 }, "before": before });
    let repo = |name: &str| {
        json!({
            "root": format!("/work/{name}"), "name": name, "branch": "main", "message": format!("feat: {name}"),
            "files": [file("old.rs", "yes"), file("src/new.rs", "no")], "more_files": 0, "made": [],
            "traces": [], "commit": null,
        })
    };
    serde_json::from_value(json!({
        "id": "aaa1", "session": "aaa1", "project": 1, "task": "login", "stage": "approval",
        "revision": revision, "since": revision, "summary": "Adds the login", "round": 0, "max_rounds": 3,
        "checks": [], "reason": null, "repos": [repo("api"), repo("web")],
    }))
    .unwrap()
}

fn stopped(revision: u64) -> Flow {
    let mut flow = flow(revision);
    flow.stage = bc_proto::Stage::Stopped;
    flow.repos.clear();
    flow
}

fn plan(status: &str, stages: &[(&str, &str)]) -> Plan {
    let spec = |id: &str| {
        json!({ "id": id, "title": format!("Stage {id}"), "kind": "task", "folders": [], "depends_on": [],
                "prompt": "do it" })
    };
    let run = |id: &str, status: &str| {
        json!({ "id": id, "status": status, "attempt": 1, "ended_at": 9, "branch": "b",
        "error": null, "session": null, "agent": null, "repos": [], "started_at": 1 })
    };
    serde_json::from_value(json!({
        "id": "login", "project": 1, "status": status, "repos": [], "finish": [],
        "stages": stages.iter().map(|(id, status)| run(id, status)).collect::<Vec<_>>(),
        "created_at": 5, "started_at": null, "ended_at": null,
        "spec": { "name": "login", "max_parallel": 2, "finish": [],
                  "stages": stages.iter().map(|(id, _)| spec(id)).collect::<Vec<_>>() },
    }))
    .unwrap()
}

fn agent(stalled_at: Millis) -> Agent {
    Agent {
        id: "g1".into(),
        project: 1,
        session: None,
        plan: None,
        role: "review".into(),
        title: "Review it".into(),
        cwd: "/work".into(),
        backend: "claude".into(),
        model: None,
        effort: None,
        status: AgentStatus::Stalled { reason: StallReason::Silent, detail: "out of quota".into() },
        doing: Some("Bash: cargo test".into()),
        used_model: None,
        usage: Default::default(),
        started_at: 1,
        ended_at: None,
        stalled_at: Some(stalled_at),
        background: vec![],
        waits: false,
        delegated: Default::default(),
    }
}

fn started() -> Driver {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Idle, 1_000_001))));
    d
}

impl Driver {
    fn flow(&mut self, flow: Flow) {
        self.change(Change::Flow(Box::new(flow)));
        self.tick(4_000);
    }

    /// The last message with a button that says so: its id and what the button carries.
    fn find(&self, text: &str) -> Option<(i64, String)> {
        self.tg.messages.iter().rev().find_map(|(id, msg)| {
            let button = msg.buttons.iter().flatten().find(|b| b.text.starts_with(text))?;
            match &button.does {
                Press::Data(data) => Some((*id, data.clone())),
                Press::Open(_) => None,
            }
        })
    }

    fn data(&self, text: &str) -> String {
        let all = || self.tg.messages.values().map(|m| &m.html).collect::<Vec<_>>();
        self.find(text).unwrap_or_else(|| panic!("no button {text}: {:#?}", all())).1
    }

    fn tap(&mut self, text: &str) {
        let data = self.data(text);
        self.press(user(), &data);
    }

    fn has(&self, text: &str) -> bool {
        self.tg.messages.values().any(|msg| msg.html.contains(text))
    }

    /// The message that holds `text`, to reply to it.
    fn with(&self, text: &str) -> i64 {
        *self.tg.messages.iter().rev().find(|(_, msg)| msg.html.contains(text)).expect(text).0
    }

    fn reply(&mut self, to: i64, text: &str) {
        let thread = project_thread(self);
        self.say(user(), Some(thread), Some(to), text);
    }

    fn write(&mut self, text: &str) {
        let thread = project_thread(self);
        self.say(user(), Some(thread), None, text);
    }

    fn last_alert(&self) -> String {
        self.alerts().last().cloned().unwrap_or_default()
    }

    fn last_act(&self) -> Option<&Action> {
        self.acts.last()
    }
}

// ---------- work to approve ----------

#[test]
fn an_approval_shows_the_work_and_commits_what_was_confirmed() {
    let mut d = started();
    d.flow(flow(10));
    let card = d.with("Adds the login");
    let html = &d.tg.messages[&card].html;
    assert!(html.contains("src/new.rs") && html.contains("api") && html.contains("web"), "{html}");
    assert!(html.contains("Left out: 1 file") && !html.contains("old.rs"), "{html}");

    d.tap("Approve");
    assert!(d.acts.is_empty(), "it is confirmed first");
    let api = d.with("feat: api");
    assert!(d.tg.buttons_of(api).is_empty() && d.has("feat: web"));
    d.reply(api, "fix: the login");
    assert!(d.tg.messages[&api].html.contains("fix: the login"));
    assert!(d.acts.is_empty(), "a reply only changes the message");

    d.tap("Commit in 2 repositories");
    let Some(Action::Approve { flow, revision, commits }) = d.last_act() else { panic!("{:?}", d.acts) };
    assert_eq!((flow.as_str(), *revision), ("aaa1", 10));
    let said: Vec<_> = commits.iter().map(|c| (c.message.as_str(), c.leave_out.len())).collect();
    assert_eq!(said, [("fix: the login", 1), ("feat: web", 1)]);
}

#[test]
fn a_double_tap_approves_once_also_while_the_core_commits() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Approve");
    let yes = d.data("Commit in 2 repositories");
    d.hold_acts = true;
    d.press(user(), &yes);
    d.now += 120_000;
    d.press(user(), &yes);
    assert_eq!((d.acts.len(), d.last_alert().as_str()), (1, "Already answered"));
    d.hold_acts = false;
    d.settle();
    d.press(user(), &yes);
    assert_eq!(d.acts.len(), 1);
}

#[test]
fn an_empty_commit_message_is_not_approved() {
    let mut d = started();
    let mut empty = flow(10);
    empty.repos[0].message.clear();
    d.flow(empty);
    d.tap("Approve");
    let data = {
        let (_, msg) = d.tg.messages.iter().rev().find(|(_, m)| m.html.contains("feat: web")).unwrap();
        msg.buttons[0][0].does.clone()
    };
    let Press::Data(data) = data else { panic!() };
    d.press(user(), &data);
    assert!(d.acts.is_empty());
    assert!(d.last_alert().contains("commit message"), "{}", d.last_alert());
}

#[test]
fn files_that_changed_make_a_new_card_and_end_the_old_confirmation() {
    let mut d = started();
    d.flow(flow(10));
    let card = d.data("Approve");
    d.tap("Approve");
    let yes = d.data("Commit in 2 repositories");
    // The core sees that the files changed: it asks again, and says so.
    d.act_error = Some("the files changed since you saw them".into());
    d.hold_acts = true;
    d.press(user(), &yes);
    let mut again = flow(11);
    again.reason = Some("The files changed since you saw them.".into());
    d.flow(again);
    d.hold_acts = false;
    d.settle();
    d.act_error = None;
    d.tick(4_000);
    assert!(!d.has("Approved here"), "it was not");
    assert!(d.has("It changed: see its new card"));
    assert!(d.has("the files changed since you saw them") && d.has("The files changed since you saw them."));
    for old in [card, yes] {
        d.press(user(), &old);
    }
    assert_eq!(d.acts.len(), 1, "an old button decides nothing about the new files");
}

#[test]
fn old_buttons_do_nothing_after_a_restart_and_those_of_now_still_work() {
    let mut d = started();
    d.flow(flow(10));
    let old = d.data("Approve");
    d.flow(flow(11));
    let new = d.data("Approve");
    d.restart();
    d.press(user(), &old);
    assert!(d.find("Commit in 2 repositories").is_none());
    assert!(d.last_alert().contains("changed"), "{}", d.last_alert());
    d.press(user(), &new);
    let yes = d.data("Commit in 2 repositories");
    d.restart();
    d.press(user(), &yes);
    assert!(matches!(d.last_act(), Some(Action::Approve { revision: 11, .. })), "{:?}", d.acts);
}

#[test]
fn a_number_is_not_used_again_by_a_bot_that_lost_its_memory() {
    let mut d = started();
    d.flow(flow(10));
    let old = d.data("Approve");
    d.saves.clear();
    d.now += 1_000;
    d.restart();
    d.pair();
    d.flow(flow(10));
    assert_ne!(d.data("Approve"), old);
    d.press(user(), &old);
    assert_eq!(d.last_alert(), "Out of date");
}

#[test]
fn work_solved_on_the_mac_while_it_is_confirmed_is_over_here() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Approve");
    let yes = d.data("Commit in 2 repositories");
    let mut done = flow(12);
    done.stage = bc_proto::Stage::Working;
    d.flow(done);
    assert!(d.has("Solved on the Mac") && d.has("No longer needed"));
    assert!(d.find("Approve").is_none());
    d.press(user(), &yes);
    assert!(d.acts.is_empty());
}

#[test]
fn work_is_sent_back_with_the_reply_as_the_reason() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Send back");
    let ask = d.with("What should be different?");
    d.reply(ask, "use tokens");
    let reject = Action::Reject { flow: "aaa1".into(), revision: 10, feedback: "use tokens".into() };
    assert_eq!(d.acts, [reject]);
    d.reply(ask, "again");
    assert_eq!(d.acts.len(), 1);
}

#[test]
fn a_reason_for_work_that_changed_is_not_sent() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Send back");
    let ask = d.with("What should be different?");
    d.flow(flow(11));
    d.reply(ask, "use tokens");
    assert!(d.acts.is_empty());
    assert!(d.has("That is over."));
}

#[test]
fn the_changes_come_as_text_and_as_a_file() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("See the changes");
    assert_eq!(d.last_act(), Some(&Action::ReadDiff { flow: "aaa1".into(), revision: 10 }));
    assert!(d.has("-two &lt;x&gt;"));
    assert_eq!(d.tg.files, [(Some(project_thread(&d)), "api.diff".into(), "+one\n-two <x>".into())]);
    d.tg.refuse_files = true;
    d.tap("See the changes");
    d.tick(1_000);
    assert!(d.has("could not be sent"));
}

#[test]
fn a_session_that_stopped_runs_its_checks_or_goes_on() {
    for (button, how) in [("Run checks", ChecksDecision::Run), ("Skip checks", ChecksDecision::Skip)] {
        let mut d = started();
        d.flow(stopped(10));
        d.tap(button);
        assert_eq!(d.acts, [Action::DecideChecks { flow: "aaa1".into(), revision: 10, how }]);
    }
}

#[test]
fn work_that_changed_after_it_finished_asks_about_its_checks() {
    for (button, how) in [
        ("Run checks", ChecksDecision::Run),
        ("Let agent decide", ChecksDecision::Agent),
        ("Don't run", ChecksDecision::Skip),
    ] {
        let mut d = started();
        d.flow(Flow { stage: bc_proto::Stage::AskChecks, ..stopped(10) });
        d.tap(button);
        assert_eq!(d.acts, [Action::DecideChecks { flow: "aaa1".into(), revision: 10, how }]);
    }
}

// ---------- plans ----------

#[test]
fn a_draft_shows_its_stages_and_one_that_was_edited_is_not_started_by_the_old_button() {
    let mut d = started();
    let draft = plan("draft", &[("a", "pending")]);
    d.change(Change::Plan(Box::new(draft.clone())));
    d.tick(4_000);
    assert!(d.has("Stage a"));
    let old = d.data("Start");
    let mut edited = draft;
    edited.spec.max_parallel = 3;
    d.change(Change::Plan(Box::new(edited.clone())));
    d.press(user(), &old);
    assert!(d.acts.is_empty());
    d.tick(4_000);
    d.tap("Start");
    let mark = bc_domain::waits::plan::mark(&edited);
    assert_eq!(d.acts, [Action::StartPlan { plan: "login".into(), mark }]);
}

#[test]
fn of_several_stages_that_failed_the_user_chooses_one() {
    let mut d = started();
    let broken = plan("running", &[("a", "failed"), ("b", "done"), ("c", "interrupted")]);
    d.change(Change::Plan(Box::new(broken.clone())));
    d.tick(4_000);
    d.tap("Try again: Stage c");
    let mark = bc_domain::waits::plan::mark(&broken);
    assert_eq!(d.acts, [Action::RetryPlan { plan: "login".into(), stage: Some("c".into()), mark }]);
}

// ---------- agents ----------

#[test]
fn an_agent_is_stopped_only_for_the_stall_that_was_shown() {
    let mut d = started();
    d.change(Change::Agent(Box::new(agent(100))));
    d.tick(4_000);
    assert!(d.has("Bash: cargo test") && d.has("out of quota"));
    d.tap("Stop");
    let yes = d.data("Stop it");
    d.change(Change::Agent(Box::new(agent(200))));
    d.press(user(), &yes);
    assert!(d.acts.is_empty(), "it stalled again: that is another one");
    d.tick(4_000);
    d.tap("Stop");
    d.tap("Stop it");
    assert_eq!(d.acts, [Action::StopAgent { agent: "g1".into(), stalled_at: 200 }]);
}

#[test]
fn the_work_of_an_agent_goes_to_another_backend() {
    let mut d = started();
    d.change(Change::Agent(Box::new(agent(100))));
    d.tick(4_000);
    d.tap("Hand over");
    assert!(d.find("claude").is_none(), "not to the one that stalled");
    d.tap("codex");
    let switch = Action::SwitchAgent { agent: "g1".into(), stalled_at: 100, backend: "codex".into() };
    assert_eq!(d.last_act(), Some(&switch));
}

// ---------- the screen ----------

#[test]
fn the_screen_is_sent_and_refreshed_in_the_same_message() {
    let mut d = started();
    d.tick(4_000);
    d.tap("Screen");
    let message = d.with("&lt;b&gt;done");
    let html = d.tg.messages[&message].html.clone();
    assert!(!html.contains(['│', '╭']), "{html}");
    let (count, (_, again)) = (d.tg.messages.len(), d.find("Refresh").unwrap());
    let button =
        Incoming::Button { from: user(), query: "q".into(), message: Some(message), data: again.clone() };
    d.feed(Input::Incoming { items: vec![button], next: d.offset });
    d.settle();
    assert_eq!((d.tg.messages.len(), d.acts.len()), (count, 2));
    d.press(stranger(), &again);
    assert_eq!(d.acts.len(), 2, "only for the user");
}

// ---------- commands ----------

fn conversation(id: &str, state: Activity, since: Millis) -> Change {
    let mut s = session("aaa1", 1, state, since);
    s.claude_id = Some(id.into());
    Change::Session(Box::new(s))
}

#[test]
fn clear_is_confirmed_and_never_for_another_conversation() {
    let mut d = started();
    d.change(conversation("one", Activity::Idle, 1_000_002));
    d.write("\u{200B} /clear");
    assert!(d.acts.is_empty());
    let old = d.data("Clear it");
    d.change(conversation("two", Activity::Idle, 1_000_003));
    d.press(user(), &old);
    assert!(d.acts.is_empty());
    d.write("/clear");
    d.tap("Clear it");
    let clear =
        Action::Command { session: "aaa1".into(), conversation: Some("two".into()), command: Command::Clear };
    assert_eq!(d.acts, [clear]);
    d.change(conversation("three", Activity::Idle, 1_000_004));
    assert!(d.has("The conversation is cleared"));
}

#[test]
fn compact_says_when_it_ended() {
    let mut d = started();
    d.change(conversation("one", Activity::Idle, 1_000_002));
    d.write("/compact keep the plan");
    let Some(Action::Command { command: Command::Compact { instructions }, .. }) = d.last_act() else {
        panic!("{:?}", d.acts)
    };
    assert_eq!(instructions, "keep the plan");
    d.change(conversation("one", Activity::Compacting, 1_000_003));
    assert!(!d.has("/compact</code> ended"));
    d.change(conversation("one", Activity::Idle, 1_000_004));
    assert!(d.has("/compact</code> ended"));
}

#[test]
fn everything_else_that_would_run_is_refused_also_with_a_question_open() {
    let mut d = started();
    d.change(Change::Question(question(3, 1, "aaa1", None)));
    for text in ["/model", " /exit", "\u{FEFF}!rm -rf x", "\u{200B}\n/deploy"] {
        d.write(text);
    }
    assert!(d.acts.is_empty(), "{:?}", d.acts);
    assert!(d.has("opens a menu") && d.has("ends the session") && d.has("runs in the terminal"));
}

#[test]
fn the_buttons_of_work_fit_and_other_people_cannot_press_them() {
    let mut d = started();
    let mut long = flow(i64::MAX as u64);
    long.id = format!("{}/{}", "p".repeat(80), "s".repeat(80));
    long.plan = None;
    d.flow(long);
    let approve = d.data("Approve");
    d.press(stranger(), &approve);
    d.press(group(), &approve);
    assert!(d.find("Commit in 2 repositories").is_none());
    assert!(d.longest_data <= 64, "{}", d.longest_data);
    assert!(data::shown(u64::MAX, Verb::Retry(99)).len() <= 64);
    assert!(data::ask(u64::MAX, Choice::Pick(99)).len() <= 64);
}

#[test]
fn an_answer_that_the_core_never_took_is_not_said_after_a_restart() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Approve");
    d.hold_acts = true;
    d.tap("Commit in 2 repositories");
    d.restart();
    d.hold_acts = false;
    let mut done = flow(12);
    done.stage = bc_proto::Stage::Working;
    d.flow(done);
    assert!(d.has("Solved on the Mac") && !d.has("Approved here"));
}

#[test]
fn a_commit_message_is_approved_only_when_all_of_it_is_shown() {
    let mut d = started();
    let mut long = flow(10);
    long.repos[0].message = "x".repeat(5_000);
    d.flow(long);
    d.tap("Approve");
    d.tap("Commit in 2 repositories");
    assert!(d.acts.is_empty() && d.last_alert().contains("too long"));
    let api = d.with("Commit in <b>api</b>");
    // Telegram is slow to show the new one.
    let yes = d.data("Commit in 2 repositories");
    d.hold = true;
    d.reply(api, "feat: short");
    d.press(user(), &yes);
    assert!(d.acts.is_empty());
    d.release();
    d.press(user(), &yes);
    assert_eq!(d.acts.len(), 1);
}

#[test]
fn an_empty_reason_is_not_sent() {
    let mut d = started();
    d.flow(flow(10));
    d.tap("Send back");
    d.reply(d.with("What should be different?"), " \u{200B} ");
    assert!(d.acts.is_empty() && d.has("That is empty"));
}
