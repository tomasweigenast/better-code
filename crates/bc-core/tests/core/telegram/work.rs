//! What waits for a decision, decided from the phone: with real repositories,
//! and with agents and sessions that do what the test says.

use super::*;

fn git(core: &Core, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(core.path("api")).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// A paired bot, a project whose first folder is a repository, and a session.
struct Phone {
    fake: Fake,
    core: Core,
    c: Client,
    project: Project,
    session: String,
}

impl Phone {
    fn new() -> Self {
        let fake = Fake::start(TOKEN);
        let core = Core::with_telegram(&fake.url());
        git(&core, &["init", "-q", "-b", "main"]);
        for (name, value) in [("user.name", "Ana"), ("user.email", "ana@example.com")] {
            git(&core, &["config", name, value]);
        }
        fs::write(core.path("api/old.txt"), "one\n").unwrap();
        git(&core, &["add", "-A"]);
        git(&core, &["commit", "-qm", "first"]);
        let project = core.project();
        let mut c = core.connect();
        let origin = Origin::default();
        // The user writes the messages, so that no agent has to.
        let config = ProjectConfig { checks: vec![], messages: MessagesBy::User, ..ProjectConfig::default() };
        c.project(Request::SetConfig { origin, project: project.id, config });
        paired(&core, &mut c, &fake);
        let session = c.start(Place::Folder(project.folders[0].id), SessionKind::Claude, &[]).id;
        c.wait_text(&session, "ready");
        c.hook(&session, "SessionStart", json!({"source": "startup", "session_id": "one"}));
        topic_of(&fake);
        Self { fake, core, c, project, session }
    }

    fn hook(&mut self, event: &str, payload: Value) {
        self.c.hook(&self.session.clone(), event, payload);
    }

    /// The session does a task that changes a file.
    fn works(&mut self) {
        let start = FlowStart::Text("do X".into());
        self.c.ask(Request::StartFlow { session: self.session.clone(), start });
        self.c.wait_text(&self.session.clone(), "do X");
        self.hook("UserPromptSubmit", json!({"prompt": "do X"}));
        fs::write(self.core.path("api/a.txt"), "a\n").unwrap();
    }

    fn ends_its_turn(&mut self) {
        self.hook("Stop", json!({"last_assistant_message": "did X"}));
    }

    fn at(&mut self, stage: Stage) -> Flow {
        let id = self.session.clone();
        let snapshot = self.c.wait(|s| s.flow(&id).is_some_and(|flow| flow.stage == stage));
        snapshot.flow(&id).cloned().unwrap()
    }

    /// Work that waits for the approval of the user.
    fn finishes(&mut self) -> Flow {
        self.works();
        let origin = from_session(&self.core, &self.session);
        self.c.ask(Request::Ready { origin, summary: "did X".into(), review: None });
        self.ends_its_turn();
        self.at(Stage::Approval)
    }

    /// Answers a message, once the bot knows that it was sent: a person is
    /// never as fast as a test.
    fn reply(&self, to: i64, text: &str) {
        let store = bc_store::Store::open(&self.core.path("bc.db")).unwrap();
        let known = || {
            let memory: Option<Value> = store.setting("telegram.memory").unwrap();
            let routes = memory.and_then(|memory| memory["routes"].as_array().cloned()).unwrap_or_default();
            routes.iter().any(|route| route[0] == to)
        };
        wait_until("the bot does not know its message", known);
        let mut update = in_topic(topic_of(&self.fake), text);
        update["message"]["reply_to_message"] = json!({ "message_id": to, "date": date() });
        self.fake.push_update(update);
    }

    /// The last message that says this now, once it does.
    fn message(&self, text: &str) -> i64 {
        let find = || {
            let last = |(id, _, body): &(i64, String, Value)| {
                let edits = self.fake.calls("editMessageText");
                let edit = edits.iter().rev().find(|edit| edit.body["message_id"] == *id);
                let now = edit.map_or(&body["text"], |edit| &edit.body["text"]);
                now.as_str().is_some_and(|now| now.contains(text))
            };
            created(&self.fake).into_iter().rev().find(last).map(|(id, _, _)| id)
        };
        let end = Instant::now() + PATIENCE;
        while find().is_none() {
            let sent = || self.fake.requests().into_iter().filter(|r| r.method != "getUpdates");
            assert!(Instant::now() < end, "no {text:?} in {:#?}", sent().map(|r| r.body).collect::<Vec<_>>());
            thread::sleep(Duration::from_millis(10));
        }
        find().unwrap()
    }

    /// Presses a button as it was before, wherever its message is now. It
    /// waits until the bot has answered it, and presses again if it says so.
    fn press_old(&self, (message, data, _): &(i64, String, String)) {
        loop {
            let query = format!("cb{}", next());
            self.fake.push_update(button_update(next(), &query, *message, data));
            let answer = || {
                let answers = self.fake.calls("answerCallbackQuery").into_iter();
                answers.map(|call| call.body).find(|body| body["callback_query_id"] == query)
            };
            wait_until("the button was not answered", || answer().is_some());
            let text = answer().unwrap()["text"].as_str().unwrap_or_default().to_owned();
            if !text.contains("press again") {
                return;
            }
        }
    }

    /// The button that confirms what the bot asked last. Its number is a time,
    /// so the id of a session does not look like it.
    fn yes(&self) -> (i64, String, String) {
        let (message, data, text) = wait_button(&self.fake, "k:1");
        let ask = data.rsplit_once(':').unwrap().0;
        (message, format!("{ask}:y"), text)
    }

    fn log(&self) -> Vec<String> {
        git(&self.core, &["log", "--format=%s"]).lines().map(str::to_owned).collect()
    }
}

#[test]
fn work_is_committed_with_the_message_of_the_phone_but_not_if_the_files_changed() {
    let mut p = Phone::new();
    p.finishes();
    press(&p.fake, ":diff");
    assert!(p.fake.wait_for("sendDocument", 1, WAIT));
    let sent = p.fake.calls("sendDocument").remove(0).body;
    let sent = sent.as_str().unwrap();
    assert!(sent.contains("+a") && sent.contains("filename=\"api.diff\""), "{sent}");

    let old = wait_button(&p.fake, ":approve");
    press(&p.fake, ":approve");
    p.reply(p.message("It has no message"), "feat: from the phone");
    p.message("feat: from the phone");
    let yes = p.yes();
    fs::write(p.core.path("api/a.txt"), "changed\n").unwrap();
    p.press_old(&yes);
    p.message("The files changed since you saw them.");
    assert_eq!(p.log(), ["first"]);
    // The first card is about the files as they were.
    p.press_old(&old);
    p.press_old(&yes);
    assert_eq!(p.log(), ["first"]);

    let new = || wait_button(&p.fake, ":approve").1 != old.1;
    wait_until("no new card", new);
    press(&p.fake, ":approve");
    wait_until("no new confirmation", || p.yes().1 != yes.1);
    // Twice, as with a finger that slips.
    let yes = p.yes();
    p.press_old(&yes);
    p.press_old(&yes);
    wait_until("no commit", || p.log().len() == 2);
    assert_eq!(p.log(), ["feat: from the phone", "first"]);
    assert_eq!(git(&p.core, &["show", "HEAD:a.txt"]), "changed");
}

#[test]
fn an_old_approval_does_nothing_after_a_restart_and_the_reason_reaches_the_session() {
    let mut p = Phone::new();
    let first = p.finishes();
    let approve = wait_button(&p.fake, ":approve");
    press(&p.fake, ":reject");
    let ask = p.message("What should be different?");
    p.reply(ask, "use a table");
    p.c.wait_text(&p.session.clone(), "use a table");
    p.hook("UserPromptSubmit", json!({"prompt": "use a table"}));
    fs::write(p.core.path("api/a.txt"), "b\n").unwrap();
    let origin = from_session(&p.core, &p.session);
    p.c.ask(Request::Ready { origin, summary: "did it again".into(), review: None });
    p.ends_its_turn();
    assert!(p.at(Stage::Approval).revision > first.revision);

    p.core.restart();
    p.c = p.core.connect();
    p.c.wait(|s| s.telegram.state == TelegramState::Ready);
    let asked = created(&p.fake).len();
    p.press_old(&approve);
    p.press_old(&approve);
    let confirms = created(&p.fake)[asked..].iter().filter(|m| m.2.to_string().contains("Commit in")).count();
    assert_eq!((confirms, p.log().len()), (0, 1));
}

#[test]
fn work_that_is_approved_on_the_mac_is_over_on_the_phone() {
    let mut p = Phone::new();
    let flow = p.finishes();
    press(&p.fake, ":approve");
    p.reply(p.message("It has no message"), "feat: from the phone");
    let yes = p.yes();
    let repo = &flow.repos[0];
    let commit =
        RepoCommit { root: repo.root.clone(), message: "feat: from the Mac".into(), leave_out: vec![] };
    let (origin, flow, revision) = (Origin::default(), flow.id.clone(), flow.revision);
    p.c.ok(Request::Approve { origin, flow, revision, commits: vec![commit] });
    p.press_old(&yes);
    p.message("Solved on the Mac");
    wait_until("no commit", || p.log().len() == 2);
    assert_eq!(p.log(), ["feat: from the Mac", "first"]);
}

#[test]
fn a_session_that_stopped_goes_on_without_checks() {
    let mut p = Phone::new();
    p.works();
    p.ends_its_turn();
    p.at(Stage::Stopped);
    press(&p.fake, ":skip");
    p.at(Stage::Approval);
}

#[test]
fn what_changed_after_it_finished_goes_on_without_checks() {
    let mut p = Phone::new();
    p.works();
    p.finishes();
    p.at(Stage::Approval);
    let config = ProjectConfig { messages: MessagesBy::User, ..ProjectConfig::default() };
    let (origin, project) = (Origin::default(), p.project.id);
    p.c.project(Request::SetConfig { origin, project, config });
    p.hook("UserPromptSubmit", json!({"prompt": "a comment too"}));
    std::fs::write(p.core.path("api/a.txt"), "another\n").unwrap();
    p.hook("Stop", json!({}));
    p.at(Stage::AskChecks);
    press(&p.fake, ":skip");
    p.at(Stage::Approval);
}

#[test]
fn a_plan_is_started_only_as_it_was_shown() {
    let mut p = Phone::new();
    p.core.script("headless", "cat > /dev/null; exec sleep 1000");
    let submit = |text: &str| Request::SubmitPlan {
        origin: user(&p.core),
        source: PlanSource::Text {
            plan: format!("name: login\ndefaults: {{executor: headless, checks: []}}\nstages:\n{text}"),
            files: Default::default(),
        },
        start: false,
    };
    let one = submit("  - {id: a, title: The form, folders: [api], prompt: do it}\n");
    let two = submit("  - {id: a, title: The table, folders: [api], prompt: do it}\n");
    let Reply::Plan(plan) = p.c.ask(one) else { panic!("no plan") };
    p.message("The form");
    let old = wait_button(&p.fake, ":start");
    let Reply::Plan(edited) = p.c.ask(two) else { panic!("no plan") };
    p.press_old(&old);
    let status = |s: &Snapshot, id: &str| s.plan(id).map(|plan| plan.status);
    if edited.id == plan.id {
        assert_eq!(status(&p.c.snapshot(), &plan.id), Some(PlanStatus::Draft));
    }
    p.message("The table");
    wait_until("no new card", || wait_button(&p.fake, ":start").1 != old.1);
    press(&p.fake, ":start");
    p.c.wait(|s| status(s, &edited.id) == Some(PlanStatus::Running));
}

#[test]
fn an_agent_that_stalled_is_stopped_after_a_confirmation() {
    let mut p = Phone::new();
    p.core.stop();
    p.core.idle_timeout = Duration::from_millis(400);
    p.core.start(Duration::from_secs(3600));
    p.c = p.core.connect();
    // Its command says how long it may take: its silence counts past that.
    p.core.script(
        "headless",
        r#"cat > /dev/null
line '{"type":"tool_use","id":"t","name":"Bash","input":{"command":"make world","timeout":100}}'
exec sleep 1000"#,
    );
    let (origin, role, brief) = (user(&p.core), "implement".into(), "build".into());
    let start =
        StartAgent { origin, role, brief, files: vec![], choice: AgentChoice::default(), notify: false };
    let agent = p.c.agent(Request::StartAgent(start));
    // Not what it did last: a slow machine may stop it before it says it.
    p.message("claude went silent");
    // Whatever else happens, it is the same stall.
    let stalled_at = p.c.snapshot().agent(&agent.id).unwrap().stalled_at;
    p.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "ls"}}));
    p.c.ask(Request::Ask { origin: user(&p.core), text: "Why?".into(), choices: None, risks: None });
    assert_eq!(p.c.snapshot().agent(&agent.id).unwrap().stalled_at, stalled_at);
    let stop = wait_button(&p.fake, ":stop");
    p.press_old(&stop);
    let yes = p.yes();
    assert!(p.c.snapshot().agent(&agent.id).unwrap().needs_user(), "it is confirmed first");
    p.press_old(&yes);
    p.c.wait_agent(&agent.id, |agent| agent.status == AgentStatus::Stopped);
}

#[test]
fn the_screen_of_the_session_is_shown() {
    let p = Phone::new();
    press(&p.fake, &format!("v:{}:", p.session));
    let screen = p.message("<pre>ready");
    let edits = p.fake.count("editMessageText");
    press(&p.fake, &format!("v:{}:y", p.session));
    let refreshed = |r: &crate::fake::Request| r.body["message_id"] == screen;
    wait_until("it was not refreshed", || p.fake.calls("editMessageText")[edits..].iter().any(refreshed));
}

#[test]
fn only_compact_and_clear_are_typed() {
    let mut p = Phone::new();
    let topic = topic_of(&p.fake);
    for text in ["!touch x", " \u{200B}/model", "/exit"] {
        p.fake.push_update(in_topic(topic, text));
    }
    p.message("ends the session");
    p.fake.push_update(in_topic(topic, "/compact keep the plan"));
    let session = p.session.clone();
    p.c.wait_text(&session, "/compact keep the plan");
    p.hook("PreCompact", json!({"trigger": "manual"}));
    // Claude Code says it on its screen only: no hook comes.
    p.core.connect().attach(&session, 80, 24).write("Not enough messages to compact.\r");
    p.c.wait_session(&session, |s| s.live.state == Activity::Idle);
    p.message("<code>/compact</code> ended");

    p.fake.push_update(in_topic(topic, "/clear"));
    p.press_old(&p.yes());
    p.c.wait_text(&session, "/clear");
    p.hook("SessionEnd", json!({"reason": "clear"}));
    p.hook("SessionStart", json!({"source": "clear", "session_id": "two"}));
    p.message("The conversation is cleared");
    let typed = fs::read_to_string(p.core.path("input")).unwrap();
    assert!(!typed.contains("touch") && !typed.contains("/model") && !typed.contains("/exit"), "{typed:?}");
    assert_eq!(p.project.name, "tienda");
}
