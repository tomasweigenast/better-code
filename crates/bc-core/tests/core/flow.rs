//! From a task to its commits, with a session and agents that do what the test
//! says.

use std::process::Command;
use std::thread;
use std::time::Duration;

use bc_proto::*;
use serde_json::{Value, json};

use crate::harness::{Client, Core};

/// Every agent waits until the test says that it ended.
const AGENT: &str = r#"(cat; echo) > "$BC_HOME/tmp-$BC_AGENT_ID"; mv "$BC_HOME/tmp-$BC_AGENT_ID" "$BC_HOME/brief-$BC_AGENT_ID"
wait_for "go-$BC_AGENT_ID"; answer done"#;

/// A project with two repositories, another folder of the first one and one
/// without git, and a session of Claude that is ready.
struct Work {
    core: Core,
    c: Client,
    project: Project,
    session: SessionId,
}

fn git(core: &Core, repo: &str, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(core.path(repo)).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn only(kind: StepKind) -> Vec<Vec<Step>> {
    vec![vec![Step::new(kind)]]
}

impl Work {
    fn new() -> Self {
        let core = Core::new();
        core.script("headless", AGENT);
        for repo in ["api", "web"] {
            git(&core, repo, &["init", "-q", "-b", "main"]);
            for (name, value) in [("user.name", "Ana"), ("user.email", "ana@example.com")] {
                git(&core, repo, &["config", name, value]);
            }
            std::fs::write(core.path(repo).join("old.txt"), "one\n").unwrap();
            git(&core, repo, &["add", "-A"]);
            git(&core, repo, &["commit", "-qm", "first"]);
        }
        std::fs::create_dir(core.path("docs")).unwrap();
        let folder = |name| NewFolder { path: core.path(name), alias: None };
        let mut c = core.connect();
        let project = c.project(Request::CreateProject {
            name: "tienda".into(),
            folders: ["api", "web", "api/src", "docs"].map(folder).to_vec(),
        });
        let session = c.start(Place::Folder(project.folders[0].id), SessionKind::Claude, &[]).id;
        c.wait_text(&session, "ready");
        c.hook(&session, "SessionStart", json!({"source": "startup"}));
        Self { core, c, project, session }
    }

    fn with(config: ProjectConfig) -> Self {
        let mut w = Self::new();
        w.config(config);
        w
    }

    fn config(&mut self, config: ProjectConfig) {
        let origin = Origin::default();
        self.project = self.c.project(Request::SetConfig { origin, project: self.project.id, config });
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.core.path(path), text).unwrap();
    }

    fn origin(&self) -> Origin {
        let session = Some(self.session.clone());
        Origin { session, directory: self.core.path("api"), ..Origin::default() }
    }

    fn queue(&mut self, text: &str) -> Task {
        let request = Request::AddTask { project: self.project.id, text: text.into(), session: None };
        let Reply::Task(task) = self.c.ask(request) else { panic!("no task") };
        task
    }

    #[track_caller]
    fn start(&mut self, start: FlowStart) -> Flow {
        match self.c.ask(Request::StartFlow { session: self.session.clone(), start }) {
            Reply::Flow(flow) => *flow,
            other => panic!("{other:?}"),
        }
    }

    fn hook(&mut self, event: &str, payload: Value) {
        self.c.hook(&self.session.clone(), event, payload);
    }

    /// The same with what Claude is told.
    #[track_caller]
    fn told(&mut self, event: &str, payload: Value) -> String {
        let session = self.session.clone();
        let Reply::Hook(output) =
            self.c.ask(Request::Hook { session, run: None, event: event.into(), payload })
        else {
            panic!("no answer")
        };
        let Some(output) = output.stdout else { return String::new() };
        assert_eq!(output["hookSpecificOutput"]["hookEventName"], event);
        output["hookSpecificOutput"]["additionalContext"].as_str().unwrap().to_owned()
    }

    /// The session receives a message with this text.
    #[track_caller]
    fn receives(&mut self, text: &str) {
        self.typed(text);
        self.hook("UserPromptSubmit", json!({"prompt": text}));
    }

    /// Something was typed in the session.
    #[track_caller]
    fn typed(&self, text: &str) {
        let end = std::time::Instant::now() + crate::harness::WAIT;
        loop {
            let input = std::fs::read(self.core.path("input")).unwrap_or_default();
            let input = String::from_utf8_lossy(&input).into_owned();
            if input.contains(text) {
                return;
            }
            assert!(std::time::Instant::now() < end, "no {text:?} in {input:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn ready(&mut self, summary: &str) {
        let request = Request::Ready { origin: self.origin(), summary: summary.into(), review: None };
        assert!(matches!(self.c.ask(request), Reply::Ready { .. }));
    }

    fn dismiss(&self, origin: Origin, risk: &str) -> Request {
        Request::DismissRisk { origin, risk: risk.into(), reason: "a.txt:1 is fine".into() }
    }

    /// The session says that it finished and ends its turn.
    fn finishes(&mut self, summary: &str) {
        self.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
        self.ready(summary);
        assert!(
            self.flow().needs_user()
                || matches!(self.flow().stage, Stage::Working | Stage::Fixing | Stage::Continuing)
        );
        self.hook("Stop", json!({"last_assistant_message": summary}));
    }

    #[track_caller]
    fn flow(&mut self) -> Flow {
        self.c.snapshot().flow(&self.session).cloned().expect("a flow")
    }

    #[track_caller]
    fn wait(&mut self, what: impl Fn(&Flow) -> bool) -> Flow {
        let id = self.session.clone();
        self.c.wait(|s| s.flow(&id).is_some_and(&what)).flow(&id).cloned().unwrap()
    }

    #[track_caller]
    fn at(&mut self, stage: Stage) -> Flow {
        self.wait(|flow| flow.stage == stage)
    }

    #[track_caller]
    fn closed(&mut self) {
        let id = self.session.clone();
        self.c.wait(|s| s.flow(&id).is_none());
    }

    /// Waits until a check runs, and returns its agent.
    #[track_caller]
    fn runs(&mut self, name: &str) -> AgentId {
        let running = |c: &&Check| c.name == name && c.state == CheckState::Running && c.agent.is_some();
        let flow = self.wait(|flow| flow.checks.iter().any(|c| running(&c)));
        flow.checks.iter().find(running).unwrap().agent.clone().unwrap()
    }

    fn brief(&self, agent: &str) -> String {
        self.core.read(&format!("brief-{agent}"))
    }

    fn note(&mut self, agent: &str, kind: NoteKind, title: &str) {
        let origin = Origin { agent: Some(agent.into()), ..self.origin() };
        let note = NewNote { kind, title: title.into(), body: String::new() };
        assert!(matches!(self.c.ask(Request::AddNote { origin, note }), Reply::Notes(_)));
    }

    fn ends(&self, agent: &str) {
        self.core.touch(&format!("go-{agent}"));
    }

    fn changes(&mut self, agent: &str) -> (bool, Vec<RepoChanges>) {
        let origin = Origin { agent: Some(agent.into()), ..self.origin() };
        match self.c.ask(Request::Changes { origin }) {
            Reply::Changes { many, repos, problem: None } => (many, repos),
            other => panic!("{other:?}"),
        }
    }

    fn read_changes(&mut self, agent: &str, files: &[&str], part: Option<usize>) -> Vec<DiffPart> {
        let origin = Origin { agent: Some(agent.into()), ..self.origin() };
        let files = files.iter().map(|file| file.to_string()).collect();
        match self.c.ask(Request::ReadChanges { origin, files, part }) {
            Reply::Diff(parts) => parts,
            other => panic!("{other:?}"),
        }
    }

    /// Opens everything that changed.
    fn reads_all(&mut self, agent: &str) {
        for repo in self.changes(agent).1 {
            for file in repo.files {
                let name = format!("{}/{}", repo.name, file.path);
                let parts = self.read_changes(agent, &[&name], None)[0].parts;
                (2..=parts).for_each(|part| drop(self.read_changes(agent, &[&name], Some(part))));
            }
        }
    }

    #[track_caller]
    fn passes(&mut self, name: &str) {
        let agent = self.runs(name);
        if name == "review" {
            self.reads_all(&agent);
        }
        self.note(&agent, NoteKind::ResultOk, "fine");
        self.ends(&agent);
    }

    #[track_caller]
    fn fails(&mut self, name: &str, risk: &str) {
        let agent = self.runs(name);
        self.note(&agent, NoteKind::Risk, risk);
        self.note(&agent, NoteKind::ResultFail, "it is wrong");
        self.ends(&agent);
    }

    /// The agent that writes the commit messages.
    #[track_caller]
    fn writer(&mut self) -> AgentId {
        self.at(Stage::Drafting);
        let writes = |a: &&Agent| a.role == "commit" && a.active();
        let snapshot = self.c.wait(|s| s.agents.iter().any(|a| writes(&a)));
        let id = snapshot.agents.iter().find(writes).unwrap().id.clone();
        self.brief(&id);
        id
    }

    fn propose(&mut self, agent: &str, repo: &str, message: &str) -> Reply {
        let origin = Origin { agent: Some(agent.into()), ..self.origin() };
        self.c.ask(Request::Propose { origin, repo: Some(repo.into()), message: message.into() })
    }

    #[track_caller]
    fn proposes(&mut self, messages: &[(&str, &str)]) {
        let writer = self.writer();
        for (repo, message) in messages {
            assert!(matches!(self.propose(&writer, repo, message), Reply::Ok));
        }
        self.ends(&writer);
    }

    /// What the UI proposes: everything that is not from before the task.
    fn commits(flow: &Flow) -> Vec<RepoCommit> {
        let commit = |repo: &RepoChanges| RepoCommit {
            root: repo.root.clone(),
            message: repo.message.clone(),
            leave_out: repo
                .files
                .iter()
                .filter(|file| file.before == Before::Yes)
                .map(|file| file.path.clone())
                .collect(),
        };
        flow.repos.iter().filter(|repo| repo.commit.is_none()).map(commit).collect()
    }

    fn approval(&mut self, flow: &Flow, commits: Vec<RepoCommit>) -> Request {
        let (session, revision) = (self.session.clone(), flow.revision);
        Request::Approve { origin: Origin::default(), flow: session, revision, commits }
    }

    #[track_caller]
    fn approves(&mut self) {
        let flow = self.at(Stage::Approval);
        let request = self.approval(&flow, Self::commits(&flow));
        self.c.ok(request);
    }

    fn log(&self, repo: &str) -> Vec<String> {
        git(&self.core, repo, &["log", "--format=%s"]).lines().map(str::to_owned).collect()
    }

    fn restart(&mut self) {
        self.core.restart();
        self.c = self.core.connect();
        let id = self.session.clone();
        self.c.wait_text(&id, "ready");
        self.hook("SessionStart", json!({"source": "resume"}));
    }
}

/// A session in the middle of a task that changed a file in each repository.
fn changed(config: ProjectConfig) -> Work {
    let mut w = Work::with(config);
    w.start(FlowStart::Text("do X".into()));
    w.receives("do X");
    w.write("api/a.txt", "a\n");
    w.write("web/old.txt", "one\ntwo\n");
    w
}

/// The same, once it waits for the user.
fn drafted(config: ProjectConfig) -> (Work, Flow) {
    let mut w = changed(ProjectConfig { checks: vec![], ..config });
    w.finishes("did X");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    (w, flow)
}

/// The engine's part , and all that is new here.
#[test]
fn two_tasks_get_to_their_commits_in_two_repositories() {
    let mut w = Work::new();
    // From before: they are not part of any task.
    w.write("api/mine.txt", "mine\n");
    w.write("web/old.txt", "one\nmine\n");
    w.queue("task one");
    let second = w.queue("task two");
    let flow = w.start(FlowStart::Next);
    assert_eq!((flow.stage, flow.task.as_deref()), (Stage::Working, Some("task one")));
    assert_eq!(w.c.snapshot().tasks, [second], "it is not in the queue any more");
    w.typed("bcode ready");
    w.receives("task one");
    let error = w.c.error(Request::StartFlow { session: w.session.clone(), start: FlowStart::Next });
    assert!(error.contains("already has a task"), "{error}");

    // The turn ends in the middle of the work.
    w.hook("Stop", json!({"last_assistant_message": "still working"}));
    let stopped = w.at(Stage::Stopped);
    let approve = w.approval(&stopped, vec![]);
    assert!(w.c.error(approve).contains("nothing to approve"));
    w.hook("UserPromptSubmit", json!({"prompt": "go on"}));
    assert_eq!(w.flow().stage, Stage::Working);
    w.write("api/src/new.txt", "new\n");
    w.write("web/new.txt", "new\n");
    w.finishes("did one");

    let review = w.runs("review");
    let brief = w.brief(&review);
    for text in ["task one", "did one", "- api: ", "- web: ", "api/mine.txt", "web/old.txt"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    assert!(!brief.contains("new.txt"), "{brief}");
    assert_eq!(w.c.snapshot().agent(&review).unwrap().title, "task one");
    w.passes("review");
    w.fails("tests", "new.txt:1 is empty");
    let flow = w.at(Stage::Fixing);
    assert_eq!((flow.round, flow.max_rounds), (1, 2));
    w.typed("- RISK R159ed1 new.txt:1 is empty");
    w.receives("it is wrong");
    w.write("api/src/new.txt", "better\n");
    w.finishes("fixed it");
    w.passes("review");
    w.passes("tests");
    w.proposes(&[("api", "feat: add new"), ("web", "feat: add new to the web")]);

    let flow = w.at(Stage::Approval);
    assert_eq!((flow.summary.as_deref(), &flow.reason), (Some("fixed it"), &None));
    assert!(flow.checks.iter().all(|check| check.state == CheckState::Passed));
    let api = &flow.repos[0];
    assert_eq!((api.name.as_str(), api.branch.as_deref()), ("api", Some("main")));
    assert_eq!(api.message, "feat: add new");
    let files: Vec<_> = api.files.iter().map(|file| (file.path.as_str(), file.before)).collect();
    assert_eq!(files, [("mine.txt", Before::Yes), ("src/new.txt", Before::No)]);
    let diff = Request::Diff { flow: w.session.clone(), root: api.root.clone(), path: None };
    let Reply::Text(diff) = w.c.ask(diff) else { panic!("no diff") };
    assert!(diff.contains("+better") && diff.contains("+mine"), "{diff}");
    w.approves();

    w.at(Stage::Clearing);
    assert_eq!(
        (w.log("api"), w.log("web")),
        (
            vec!["feat: add new".into(), "first".into()],
            vec!["feat: add new to the web".into(), "first".into()],
        )
    );
    assert_eq!(git(&w.core, "api", &["status", "--porcelain"]), "?? mine.txt");
    assert_eq!(git(&w.core, "web", &["status", "--porcelain"]), "M old.txt");
    w.typed("/clear");
    w.hook("SessionStart", json!({"source": "clear"}));

    w.receives("task two");
    let flow = w.flow();
    assert_eq!((flow.task.as_deref(), flow.round, flow.checks.len()), (Some("task two"), 0, 0));
    w.write("web/new.txt", "newer\n");
    w.finishes("did two");
    w.passes("review");
    w.passes("tests");
    w.proposes(&[("web", "fix: make it newer")]);
    let flow = w.at(Stage::Approval);
    assert_eq!(flow.repos.len(), 2, "the user sees what stays");
    w.approves();
    w.at(Stage::Clearing);
    assert_eq!((w.log("api").len(), w.log("web").len()), (2, 3));
    w.hook("SessionStart", json!({"source": "clear"}));
    w.closed();
    for repo in ["api", "web"] {
        let all = git(&w.core, repo, &["log", "--all", "--format=%B%an%ae%D"]);
        assert!(!all.contains("bc") && !all.to_lowercase().contains("claude"), "{all}");
        assert_eq!(git(&w.core, repo, &["branch", "--format=%(refname:short)"]), "main");
    }
}

#[test]
fn a_restart_at_any_moment_loses_and_repeats_nothing() {
    let mut w = Work::new();
    w.queue("task one");
    w.start(FlowStart::Next);
    // Before the session received it.
    w.typed("task one");
    w.restart();
    w.receives("task one");
    assert_eq!(w.flow().stage, Stage::Working);
    assert_eq!(w.c.snapshot().tasks, []);

    // In the middle of its turn.
    w.restart();
    w.receives("Your turn was cut");
    w.write("api/a.txt", "a\n");
    w.write("web/a.txt", "a\n");
    w.finishes("did it");

    let old = w.runs("review");
    w.restart();
    assert_eq!(w.c.snapshot().agent(&old).unwrap().status, AgentStatus::Interrupted);
    let new = w.runs("review");
    assert_ne!(old, new);
    w.passes("review");
    // What already passed does not run again.
    w.runs("tests");
    w.restart();
    w.runs("tests");
    assert_eq!(w.flow().checks[0].state, CheckState::Passed);
    w.fails("tests", "bug");
    w.at(Stage::Fixing);
    w.typed("RISK R7b0da2 bug");
    w.restart();
    w.receives("RISK R7b0da2 bug");
    assert_eq!(w.flow().round, 1);
    // It stopped without saying anything.
    w.hook("Stop", json!({}));
    let stopped = w.at(Stage::Stopped);
    w.restart();
    assert_eq!(w.flow(), stopped);
    let (session, revision) = (w.session.clone(), stopped.revision);
    w.c.ok(Request::DecideChecks {
        origin: Origin::default(),
        flow: session,
        revision,
        how: ChecksDecision::Run,
    });
    w.passes("review");
    w.passes("tests");

    // One message was already written.
    let writer = w.writer();
    assert!(matches!(w.propose(&writer, "api", "feat: api"), Reply::Ok));
    w.restart();
    let writer = w.writer();
    assert!(!w.brief(&writer).contains("## api ("), "only the ones that are missing");
    w.proposes(&[("web", "feat: web")]);
    let approval = w.at(Stage::Approval);
    w.restart();
    assert_eq!(w.flow(), approval);

    // A hook of git takes its time in the second repository.
    let hook = w.core.path("web/.git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let wait = format!(
        "#!/bin/sh\necho x >> '{0}/hooks'\nuntil [ -e '{0}/go' ]; do sleep 0.02; done\n",
        w.core.path("").display()
    );
    std::fs::write(&hook, wait).unwrap();
    Command::new("chmod").arg("+x").arg(&hook).status().unwrap();
    w.approves();
    w.wait(|flow| flow.repos.iter().any(|repo| repo.commit.is_some()));
    w.core.read("hooks");
    // Git goes on without the core that started it.
    let go = w.core.path("go");
    let later = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        std::fs::write(go, "").unwrap();
    });
    w.restart();
    later.join().unwrap();
    w.at(Stage::Clearing);
    assert_eq!(
        (w.log("api"), w.log("web")),
        (vec!["feat: api".to_owned(), "first".into()], vec!["feat: web".to_owned(), "first".into()],)
    );
    w.restart();
    w.typed("/clear");
    assert_eq!(w.flow().stage, Stage::Clearing);
    w.hook("SessionStart", json!({"source": "clear"}));
    w.closed();
    w.restart();
    assert_eq!(w.c.snapshot().flows, []);
}

#[test]
fn a_risk_that_survives_the_corrections_is_never_committed_alone() {
    let checks = only(StepKind::Review);
    let mut w = changed(ProjectConfig { checks, max_rounds: 1, auto_approve: true, ..Default::default() });
    w.finishes("did X");
    w.fails("review", "bug");
    w.receives("RISK R7b0da2 bug");
    w.finishes("fixed");
    w.fails("review", "the bug is still there");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.unwrap().contains("still find problems"));
    assert_eq!((flow.round, flow.checks[0].state), (1, CheckState::Failed));
    assert_eq!(flow.checks[0].findings[0].title, "the bug is still there");
    thread::sleep(Duration::from_millis(50));
    assert_eq!((w.log("api").len(), w.log("web").len()), (1, 1));

    // Rejected, it has all the rounds again.
    let revision = w.flow().revision;
    let feedback = "do it differently".into();
    w.c.ok(Request::Reject { flow: w.session.clone(), revision, feedback });
    w.receives("do it differently");
    w.finishes("other way");
    w.passes("review");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    w.at(Stage::Clearing);
    assert_eq!((w.log("api").len(), w.log("web").len()), (2, 2), "nothing to ask about this time");
}

/// The id of the risk "bug".
const BUG: &str = "R7b0da2";

/// A session that dismissed the risk that the review found, and finished. The
/// core restarted in the middle.
fn dismissed(auto_approve: bool) -> Work {
    let checks = only(StepKind::Review);
    let mut w = changed(ProjectConfig { checks, auto_approve, ..Default::default() });
    w.finishes("did X");
    w.fails("review", "bug");
    w.typed("bcode note dismiss <id> --body");
    w.receives("RISK R7b0da2 bug");
    w.c.ok(w.dismiss(w.origin(), BUG));
    w.restart();
    let kept = w.flow().dismissed;
    assert_eq!((kept[0].id.as_str(), kept[0].title.as_str()), (BUG, "bug"));
    w.receives("Your turn was cut");
    w.finishes("nothing to fix");
    w
}

#[test]
fn a_dismissed_risk_that_the_review_leaves_out_gets_to_the_approval() {
    let mut w = dismissed(false);
    let review = w.runs("review");
    let brief = w.brief(&review);
    assert!(brief.contains("- R7b0da2: bug (the author says: a.txt:1 is fine)"), "{brief}");
    w.passes("review");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert_eq!((flow.round, &flow.reason), (1, &None), "no other round, and nothing in the way");
    assert_eq!(flow.dismissed[0].reason, "a.txt:1 is fine");
    w.approves();
    w.at(Stage::Clearing);
}

#[test]
fn a_dismissed_risk_that_the_review_repeats_goes_back_to_the_session() {
    let mut w = dismissed(false);
    w.fails("review", "R7b0da2 it does break");
    let flow = w.at(Stage::Fixing);
    assert_eq!((flow.round, flow.dismissed), (2, vec![]));
    w.typed("it does break");
}

#[test]
fn a_dismissed_risk_is_never_approved_alone() {
    let mut w = dismissed(true);
    w.passes("review");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.unwrap().contains("are not real"));
    assert_eq!((w.log("api").len(), w.log("web").len()), (1, 1));
}

#[test]
fn only_who_does_the_work_dismisses_a_risk() {
    let checks = only(StepKind::Review);
    let mut w = changed(ProjectConfig { checks, ..Default::default() });
    w.finishes("did X");
    let review = w.runs("review");
    w.fails("review", "bug");
    w.receives("RISK R7b0da2 bug");
    let agent = Origin { agent: Some(review), ..w.origin() };
    let user = Origin { session: None, ..w.origin() };
    for origin in [agent, user] {
        let request = w.dismiss(origin, BUG);
        assert!(w.c.error(request).contains("only who does the work"));
    }
    let unknown = w.dismiss(w.origin(), "R000000");
    assert!(w.c.error(unknown).contains("not an open risk"));
    assert_eq!(w.flow().dismissed, []);
}

#[test]
fn an_agent_that_does_not_say_what_it_found_is_not_a_yes() {
    let checks = only(StepKind::Review);
    let mut w = changed(ProjectConfig { checks, auto_approve: true, commit: false, ..Default::default() });
    w.finishes("did X");
    let agent = w.runs("review");
    w.ends(&agent);
    let flow = w.at(Stage::Approval);
    let reason = flow.reason.unwrap();
    assert!(reason.contains("review: it ended without saying `bcode result`: done"), "{reason}");
    assert_eq!(flow.repos.len(), 2, "without commits there is still something to see");

    // The user stops one.
    let revision = flow.revision;
    w.c.ok(Request::Reject { flow: w.session.clone(), revision, feedback: String::new() });
    w.receives("Ask me");
    w.finishes("again");
    let agent = w.runs("review");
    w.c.ok(Request::StopAgent { agent });
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.unwrap().contains("review: it was stopped"));
}

#[test]
fn commits_what_the_user_saw_and_nothing_else() {
    let (mut w, flow) = drafted(ProjectConfig { clear: false, next: false, ..Default::default() });
    let commits = Work::commits(&flow);

    // The files are not the ones of the approval.
    w.write("api/a.txt", "changed\n");
    let mut mine = commits.clone();
    mine[0].message = "feat: my message".into();
    let request = w.approval(&flow, mine);
    assert!(w.c.error(request).contains("changed since you saw them"));
    let again = w.at(Stage::Approval);
    assert_ne!(again.revision, flow.revision);
    assert_eq!(again.repos[0].message, "feat: my message", "it is not lost");
    let request = w.approval(&flow, commits.clone());
    assert!(w.c.error(request).contains("changed since you saw it"));

    let try_with = |w: &mut Work, change: &dyn Fn(&mut Vec<RepoCommit>)| {
        let flow = w.flow();
        let mut commits = commits.clone();
        change(&mut commits);
        let request = w.approval(&flow, commits);
        w.c.error(request)
    };
    let error = try_with(&mut w, &|c| c[0].message = "feat: x\n\nCo-Authored-By: Claude <x@y.z>".into());
    assert!(error.contains("Co-Authored-By: Claude") && error.contains("the commit message"), "{error}");
    let error = try_with(&mut w, &|c| c[0].message = " ".into());
    assert!(error.contains("api needs a commit message"), "{error}");
    let error = try_with(&mut w, &|c| c[0].leave_out = vec!["nope".into()]);
    assert!(error.contains("nope is not one of the changes of api"), "{error}");
    let error = try_with(&mut w, &|c| c[0].root = "/tmp".into());
    assert!(error.contains("no changes to commit"), "{error}");
    // Neither the session nor an agent approves its own work.
    let origin = w.origin();
    let (session, revision) = (w.session.clone(), w.flow().revision);
    let request = Request::Approve { origin: origin.clone(), flow: session, revision, commits: vec![] };
    assert!(w.c.error(request).contains("only the user"));
    let config = ProjectConfig { guard: false, ..Default::default() };
    let request = Request::SetConfig { origin, project: w.project.id, config };
    assert!(w.c.error(request).contains("only the user"));
    assert_eq!(w.log("api").len(), 1);

    let mut only_api = commits;
    only_api.truncate(1);
    let flow = w.flow();
    let request = w.approval(&flow, only_api);
    w.c.ok(request);
    w.closed();
    assert_eq!((w.log("api")[0].as_str(), w.log("web").len()), ("feat: api", 1));
    assert_eq!(git(&w.core, "api", &["show", "HEAD:a.txt"]), "changed");
}

#[test]
fn the_guard_looks_at_the_files_and_the_branch_too() {
    let mut w = changed(ProjectConfig { checks: vec![], auto_approve: true, ..Default::default() });
    w.write("api/a.txt", "run bcode note add\n");
    git(&w.core, "web", &["switch", "-qc", "bcode/task-1"]);
    w.finishes("did X");
    let writer = w.writer();
    let refused = w.propose(&writer, "api", "feat: x, as BC_HOME says");
    assert!(matches!(&refused, Reply::Error(e) if e.contains("BC_HOME")), "{refused:?}");
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.as_deref().unwrap().contains("better-code or an AI was there"));
    let trace = |place, text: &str| vec![Trace { place, text: text.into() }];
    assert_eq!(flow.repos[0].traces, trace(TracePlace::File("a.txt".into()), "bcode note"));
    assert_eq!(flow.repos[1].traces, trace(TracePlace::Branch, "bcode/task-1"));
    let request = w.approval(&flow, Work::commits(&flow));
    assert!(w.c.error(request).contains("\"bcode note\" in a.txt"));
    // Each project decides.
    let config = ProjectConfig { guard: false, clear: false, next: false, ..w.project.config.clone() };
    w.config(config);
    w.approves();
    w.closed();
    assert_eq!((w.log("api").len(), w.log("web").len()), (2, 2));
}

#[test]
fn a_commit_that_git_refuses_goes_back_to_the_user() {
    let (mut w, _) = drafted(ProjectConfig { clear: false, ..Default::default() });
    let hook = w.core.path("web/.git/hooks/commit-msg");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\ngrep -q JIRA \"$1\" || { echo 'no ticket' >&2; exit 1; }\n").unwrap();
    Command::new("chmod").arg("+x").arg(&hook).status().unwrap();
    w.approves();
    let flow = w.wait(|flow| flow.reason.is_some());
    assert_eq!(flow.stage, Stage::Approval);
    assert!(
        flow.reason.as_deref().unwrap().contains("web was not committed: git failed: no ticket"),
        "{flow:?}"
    );
    assert_eq!(flow.repos[0].commit.as_deref(), Some(git(&w.core, "api", &["rev-parse", "HEAD"]).as_str()));
    let mut commits = Work::commits(&flow);
    assert_eq!(commits.len(), 1, "the first one is done");
    commits[0].message = "feat: web\n\nJIRA-1".into();
    let request = w.approval(&flow, commits);
    w.c.ok(request);
    w.closed();
    assert_eq!((w.log("api").len(), w.log("web").len()), (2, 2));
}

#[test]
fn talking_to_the_session_withdraws_the_approval() {
    let (mut w, flow) = drafted(ProjectConfig { clear: false, next: false, ..Default::default() });
    w.hook("UserPromptSubmit", json!({"prompt": "/compact"}));
    assert_eq!(w.flow().revision, flow.revision);
    // A question changes nothing.
    w.hook("UserPromptSubmit", json!({"prompt": "why?"}));
    let request = w.approval(&flow, Work::commits(&flow));
    assert!(w.c.error(request).contains("nothing to approve"));
    assert_eq!(w.flow().stage, Stage::Continuing);
    w.hook("Stop", json!({}));
    let back = w.at(Stage::Approval);
    assert_eq!(back.repos, flow.repos);

    w.hook("UserPromptSubmit", json!({"prompt": "do Y too"}));
    w.write("api/y.txt", "y\n");
    w.hook("Stop", json!({}));
    let stopped = w.at(Stage::Stopped);
    let mut skip = |revision| {
        let (session, origin) = (w.session.clone(), Origin::default());
        w.c.ask(Request::DecideChecks { origin, flow: session, revision, how: ChecksDecision::Skip })
    };
    assert!(matches!(skip(flow.revision), Reply::Error(_)));
    assert!(matches!(skip(stopped.revision), Reply::Ok));
    let writer = w.writer();
    let brief = w.brief(&writer);
    assert!(brief.contains("do X") && brief.contains("do Y too"), "{brief}");
    assert!(brief.contains("## api ("), "the old message does not count");
    w.proposes(&[("api", "feat: x and y"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert_eq!(flow.reason.as_deref(), Some("The checks were skipped."));
    w.approves();
    w.closed();
    assert_eq!(w.log("api")[0], "feat: x and y");
}

#[test]
fn the_checks_go_on_while_the_session_answers() {
    let mut w = changed(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    w.finishes("did X");
    let review = w.runs("review");
    let told = w.told("UserPromptSubmit", json!({"prompt": "how is it going?"}));
    assert!(told.contains("(review)") && told.contains("bcode checks keep"), "{told}");
    // What it finds waits for the answer.
    w.fails("review", "bug");
    let flow = w.wait(|flow| flow.checks[0].state == CheckState::Failed);
    assert_eq!((flow.stage, flow.checks[0].agent.as_ref()), (Stage::Checking, Some(&review)));
    w.hook("Stop", json!({}));
    assert_eq!(w.at(Stage::Fixing).round, 1);
    w.receives("RISK R7b0da2 bug");
}

#[test]
fn the_session_says_what_happens_with_its_checks() {
    let mut w = changed(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    let says = |w: &Work, how, why: Option<&str>| Request::SessionChecks {
        origin: w.origin(),
        how,
        why: why.map(str::to_owned),
    };
    w.finishes("did X");
    let old = w.runs("review");
    let request = says(&w, SessionChecks::Skip, Some("no"));
    assert!(w.c.error(request).contains("only while the checks run"), "nobody wrote to it");

    w.hook("UserPromptSubmit", json!({"prompt": "do Y too"}));
    let agent = Origin { agent: Some(old.clone()), ..w.origin() };
    let request = Request::SessionChecks { origin: agent, how: SessionChecks::Skip, why: Some("no".into()) };
    assert!(w.c.error(request).contains("only the session"));
    let request = says(&w, SessionChecks::Run, None);
    w.c.ok(request);
    w.c.wait_agent(&old, |agent| agent.status == AgentStatus::Stopped);
    assert_eq!(w.flow().stage, Stage::Continuing);
    // Escape has no hook: Claude says a while later that it is idle.
    w.hook("Notification", json!({"notification_type": "idle_prompt"}));
    let new = w.runs("review");
    assert_ne!(new, old);

    w.hook("UserPromptSubmit", json!({"prompt": "do not review it"}));
    let request = says(&w, SessionChecks::Skip, Some("you asked for it"));
    w.c.ok(request);
    w.c.wait_agent(&new, |agent| agent.status == AgentStatus::Stopped);
    w.hook("Stop", json!({}));
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert_eq!(flow.reason.as_deref(), Some("The agent skipped the checks: you asked for it"));
}

#[test]
fn a_change_during_the_checks_is_asked_about_and_left_to_the_session() {
    let mut w = changed(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    w.finishes("did X");
    let old = w.runs("review");
    w.hook("UserPromptSubmit", json!({"prompt": "do Y too"}));
    w.hook("PostToolUse", json!({"tool_name": "Edit", "tool_input": {}}));
    w.hook("Stop", json!({}));
    let flow = w.at(Stage::AskChecks);
    w.c.wait_agent(&old, |agent| agent.status == AgentStatus::Stopped);

    let decide =
        |origin, how| Request::DecideChecks { origin, flow: flow.id.clone(), revision: flow.revision, how };
    // The session does not answer for the user.
    let request = decide(w.origin(), ChecksDecision::Run);
    assert!(w.c.error(request).contains("only the user"));
    w.c.ok(decide(Origin::default(), ChecksDecision::Agent));
    w.typed("bcode checks skip");
    let input = String::from_utf8_lossy(&std::fs::read(w.core.path("input")).unwrap()).into_owned();
    let asked = &input[input.rfind("I leave it to you").unwrap()..];
    assert!(!asked.contains("bcode ready"), "it has nothing to finish: {asked}");
    w.hook("UserPromptSubmit", json!({"prompt": "decide"}));
    let request = Request::SessionChecks { origin: w.origin(), how: SessionChecks::Run, why: None };
    w.c.ok(request);
    w.hook("Stop", json!({}));
    assert_ne!(w.runs("review"), old);

    let session = w.session.clone();
    let new = w.runs("review");
    w.c.ok(Request::StopFlow { flow: session });
    w.closed();
    w.c.wait_agent(&new, |agent| agent.status == AgentStatus::Stopped);
}

#[test]
fn what_a_session_does_on_its_own_is_checked_only_if_the_user_wants() {
    let mut w = Work::with(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    w.write("api/a.txt", "a\n");
    w.finishes("did it on my own");
    let flow = w.at(Stage::AskChecks);
    assert!(flow.checks.is_empty());
    let (origin, revision) = (Origin::default(), flow.revision);
    w.c.ok(Request::DecideChecks { origin, flow: flow.id, revision, how: ChecksDecision::Run });
    w.runs("review");
}

#[test]
fn a_session_that_ends_can_go_on_later() {
    let mut w = changed(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    w.finishes("did X");
    w.runs("review");
    let session = w.session.clone();
    w.c.ok(Request::Kill { session: session.clone() });
    w.c.wait_session(&session, |s| !s.running());
    assert_eq!(w.flow().stage, Stage::Checking, "its checks go on");
    w.fails("review", "bug");
    let flow = w.at(Stage::Stopped);
    assert!(flow.reason.unwrap().contains("The session ended"));
    // It is told what it was not.
    w.c.session(Request::Resume { session, size: Size::default() });
    w.hook("SessionStart", json!({"source": "resume"}));
    w.receives("RISK R7b0da2 bug");
    assert_eq!(w.flow().stage, Stage::Fixing);
}

#[test]
fn work_that_was_not_a_task() {
    let mut w = Work::with(ProjectConfig { checks: vec![], auto_approve: true, ..Default::default() });
    w.write("api/a.txt", "a\n");
    // The user asks for the checks.
    let flow = w.start(FlowStart::Checks);
    assert_eq!(flow.task, None);
    w.proposes(&[("api", "feat: api")]);
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.unwrap().contains("nobody has seen them"));
    assert_eq!(flow.repos[0].files[0].before, Before::No);
    let session = w.session.clone();
    w.c.ok(Request::StopFlow { flow: session.clone() });
    w.closed();
    assert!(w.c.error(Request::StopFlow { flow: session }).contains("no task"));
    // Or the session says it.
    w.finishes("did it on my own");
    assert_eq!(w.at(Stage::Drafting).summary.as_deref(), Some("did it on my own"));

    let agent = Origin { agent: Some("nope".into()), ..w.origin() };
    let request = Request::Propose { origin: agent, repo: None, message: "x".into() };
    assert!(w.c.error(request).contains("nobody asked you"));
    let nobody = Origin { directory: w.core.path("api"), ..Origin::default() };
    assert!(
        w.c.error(Request::Ready { origin: nobody, summary: "x".into(), review: None })
            .contains("from the session")
    );
}

#[test]
fn every_claude_check_rejects_whole_reads_of_long_files() {
    let mut w = Work::with(ProjectConfig {
        checks: vec![vec![
            Step::new(StepKind::Review),
            Step::new(StepKind::Tests),
            Step { name: "lint".into(), prompt: "run the linter".into(), ..Step::new(StepKind::Custom) },
        ]],
        ..Default::default()
    });
    w.start(FlowStart::Text("do X".into()));
    w.receives("do X");
    w.write("api/long.txt", &format!("{}x", "x\n".repeat(350)));
    w.write("api/short.txt", &"x\n".repeat(350));
    w.finishes("did X");
    let mut agents = Vec::new();
    for name in ["review", "tests", "lint"] {
        let agent = w.runs(name);
        let settings = w.core.agent_settings(&agent);
        assert_eq!(settings.pointer("/hooks/PreToolUse/0/matcher").unwrap(), "Read|Bash");
        agents.push(agent);
    }

    let cwd = w.core.path("api");
    let before = |c: &mut Client, agent: &str, tool, input| {
        let payload = json!({"tool_name": tool, "tool_input": input, "cwd": cwd});
        match c.ask(Request::AgentHook { agent: agent.into(), event: "PreToolUse".into(), payload }) {
            Reply::Hook(output) => output.stdout,
            other => panic!("{other:?}"),
        }
    };
    for agent in &agents {
        for (tool, input) in
            [("Read", json!({"file_path": "long.txt"})), ("Bash", json!({"command": "cat long.txt"}))]
        {
            let output = before(&mut w.c, agent, tool, input).unwrap();
            assert_eq!(output["hookSpecificOutput"]["permissionDecision"], "deny");
            let reason = output["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap();
            assert!(reason.contains("long.txt, more than 350 lines"), "{reason}");
        }
        assert_eq!(before(&mut w.c, agent, "Bash", json!({"command": "cat short.txt"})), None);
        assert_eq!(before(&mut w.c, agent, "Read", json!({"file_path": "long.txt", "limit": 100})), None);
    }

    w.config(ProjectConfig { read_guard: None, ..w.project.config.clone() });
    for agent in &agents {
        assert_eq!(before(&mut w.c, agent, "Bash", json!({"command": "cat long.txt"})), None);
        w.ends(agent);
    }
}

#[test]
fn every_check_runs_as_the_project_says() {
    let mut w = Work::new();
    let spec = w.core.script(
        "codex",
        r#"(cat; echo) > "$BC_HOME/tmp-$BC_AGENT_ID"; mv "$BC_HOME/tmp-$BC_AGENT_ID" "$BC_HOME/brief-$BC_AGENT_ID"
wait_for "go-$BC_AGENT_ID"; echo done"#,
    );
    let backend = Request::SetBackend { name: "codex".into(), spec: Some(spec) };
    w.c.ok(backend);
    let choice = |backend: &str| AgentChoice {
        backend: Some(backend.into()),
        model: Some("big".into()),
        effort: None,
    };
    let custom = |name: &str, edits, choice| Step {
        name: name.into(),
        prompt: format!("look at {name}"),
        edits,
        choice,
        ..Step::new(StepKind::Custom)
    };
    let error = {
        let config =
            ProjectConfig { checks: vec![vec![custom("x", false, choice("nope"))]], ..Default::default() };
        w.c.error(Request::SetConfig { origin: Origin::default(), project: w.project.id, config })
    };
    assert!(error.contains("nope"), "{error}");
    let empty = ProjectConfig { checks: vec![vec![]], ..Default::default() };
    let request = Request::SetConfig { origin: Origin::default(), project: w.project.id, config: empty };
    assert!(w.c.error(request).contains("is empty"));

    let group = vec![custom("perf", false, choice("codex")), custom("docs", true, AgentChoice::default())];
    w.config(ProjectConfig { checks: vec![group, vec![Step::new(StepKind::Review)]], ..Default::default() });
    w.start(FlowStart::Text("do X".into()));
    w.receives("do X");
    w.finishes("did X");
    // At the same time.
    let (perf, docs) = (w.runs("perf"), w.runs("docs"));
    let snapshot = w.c.snapshot();
    let (perf, docs) = (snapshot.agent(&perf).unwrap(), snapshot.agent(&docs).unwrap());
    assert_eq!((perf.backend.as_str(), perf.model.as_deref()), ("codex", Some("big")));
    assert_eq!(
        (perf.role.as_str(), docs.role.as_str(), docs.backend.as_str()),
        ("step", "step-edit", "claude")
    );
    assert_eq!(perf.title, "perf: do X");
    assert!(w.brief(&perf.id).contains("\"perf\"") && w.brief(&docs.id).contains("look at docs"));
    w.passes("perf");
    assert_eq!(w.flow().checks[2].state, CheckState::Pending);
    w.passes("docs");
    w.passes("review");
    w.at(Stage::Approval);
    assert_eq!(w.flow().repos, [], "nothing changed");
    w.approves();
    w.at(Stage::Clearing);
}

#[test]
fn takes_only_the_tasks_that_are_for_it() {
    let mut w = Work::with(ProjectConfig { checks: vec![], clear: false, ..Default::default() });
    let place = Place::Folder(w.project.folders[1].id);
    let other = w.c.start(place, SessionKind::Claude, &[]).id;
    w.queue("for anybody");
    let text = "for the other one".into();
    w.c.ask(Request::AddTask { project: w.project.id, text, session: Some(other.clone()) });
    let task = w.c.snapshot().tasks[1].id;
    w.c.ok(Request::MoveTask { task, to: 0 });
    let error = w.c.error(Request::StartFlow { session: w.session.clone(), start: FlowStart::Task(99) });
    assert!(error.contains("no task t99"), "{error}");
    assert_eq!(w.start(FlowStart::Next).task.as_deref(), Some("for anybody"));
    w.receives("for anybody");
    w.finishes("done");
    w.approves();
    w.closed();
    assert_eq!(w.c.snapshot().tasks.len(), 1);
    let error = w.c.error(Request::StartFlow { session: w.session.clone(), start: FlowStart::Next });
    assert!(error.contains("no task in the queue"), "{error}");
    // Without the session, any other can take it.
    w.c.ok(Request::Kill { session: other.clone() });
    w.c.wait_session(&other, |s| !s.running());
    w.c.ok(Request::RemoveSession { session: other });
    assert_eq!(w.c.snapshot().tasks[0].session, None);
    assert_eq!(w.start(FlowStart::Next).task.as_deref(), Some("for the other one"));
}

#[test]
fn compacts_the_session_while_the_checks_run() {
    for (used, above, compacts) in
        [(30, Some(50), false), (80, Some(50), true), (0, Some(0), true), (99, None, false)]
    {
        let checks = only(StepKind::Review);
        let mut w = changed(ProjectConfig { checks, compact_above: above, ..Default::default() });
        let payload = json!({"context_window": {"used_percentage": used}});
        let session = w.session.clone();
        w.c.ok(Request::StatusLine { session, run: None, payload });
        w.finishes("did X");
        w.runs("review");
        if compacts {
            w.typed("/compact While you compact");
            // The correction waits for it.
            w.hook("PreCompact", json!({}));
            w.fails("review", "bug");
            w.at(Stage::Fixing);
            thread::sleep(Duration::from_millis(50));
            let input = std::fs::read(w.core.path("input")).unwrap();
            assert!(!String::from_utf8_lossy(&input).contains("RISK R7b0da2 bug"));
            w.hook("SessionStart", json!({"source": "compact"}));
            w.receives("RISK R7b0da2 bug");
        } else {
            thread::sleep(Duration::from_millis(100));
            let input = std::fs::read(w.core.path("input")).unwrap();
            assert!(!String::from_utf8_lossy(&input).contains("/compact"), "{used} {above:?}");
        }
    }
}

#[test]
fn a_clear_that_nobody_reports_does_not_stop_the_queue() {
    let mut w = Work::with(ProjectConfig { checks: vec![], ..Default::default() });
    w.core.clear_timeout = Duration::from_millis(50);
    w.restart();
    w.queue("one");
    w.queue("two");
    w.start(FlowStart::Next);
    w.receives("one");
    w.finishes("done");
    w.approves();
    w.receives("two");
}

#[test]
fn tells_claude_how_to_do_some_things() {
    let mut w = Work::new();
    let mut before = |tool: &str, input: Value| {
        let payload = json!({"tool_name": tool, "tool_input": input, "cwd": w.core.path("api")});
        let request =
            Request::Hook { session: w.session.clone(), run: None, event: "PreToolUse".into(), payload };
        let Reply::Hook(output) = w.c.ask(request) else { panic!("no answer") };
        output.stdout.map(|answer| {
            assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny");
            answer["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap().to_owned()
        })
    };
    let reason = before("AskUserQuestion", json!({"questions": []})).unwrap();
    assert!(reason.contains("`bcode ask`"), "{reason}");
    for tool in ["Agent", "Task", "Workflow"] {
        let reason = before(tool, json!({"prompt": "look for x"})).unwrap();
        assert!(
            reason.starts_with("Native subagents (the Agent and Workflow tools) are disabled"),
            "{tool}: {reason}"
        );
    }
    assert_eq!(before("TaskCreate", json!({})), None, "it is only a list of things to do");
    let long = w.core.path("web/long.txt");
    std::fs::write(&long, "x\n".repeat(351)).unwrap();
    std::fs::write(w.core.path("api/short.txt"), "x\n".repeat(350)).unwrap();
    let reason = before("Read", json!({"file_path": long})).unwrap();
    assert!(reason.contains("web/long.txt, more than 350 lines"), "{reason}");
    assert_eq!(before("Read", json!({"file_path": long, "limit": 100})), None);
    for command in ["cat", "less", "more", "head -n 1000", "tail -n +1"] {
        let command = format!("{command} {}", long.display());
        assert!(before("Bash", json!({"command": command})).is_some(), "{command}");
    }
    for command in ["head", "head -n 50"] {
        let command = format!("{command} {}", long.display());
        assert_eq!(before("Bash", json!({"command": command})), None, "{command}");
    }
    assert!(before("Bash", json!({"command": "cat ../web/../web/long.txt"})).is_some());
    assert_eq!(before("Read", json!({"file_path": w.core.path("api/short.txt")})), None);
    assert_eq!(before("Read", json!({"file_path": w.core.path("missing")})), None);
    w.config(ProjectConfig { read_guard: None, ..Default::default() });
    let payload = json!({"tool_name": "Read", "tool_input": {"file_path": long}, "cwd": w.core.path("api")});
    let request =
        Request::Hook { session: w.session.clone(), run: None, event: "PreToolUse".into(), payload };
    assert!(matches!(w.c.ask(request), Reply::Hook(HookOutput { stdout: None })));
}

#[test]
fn a_long_file_is_known_by_its_real_path_too() {
    use std::os::unix::fs::symlink;
    let mut w = Work::new();
    let mut refused = |file: std::path::PathBuf| {
        let payload =
            json!({"tool_name": "Read", "tool_input": {"file_path": file}, "cwd": w.core.path("api")});
        let request =
            Request::Hook { session: w.session.clone(), run: None, event: "PreToolUse".into(), payload };
        let Reply::Hook(output) = w.c.ask(request) else { panic!("no answer") };
        output.stdout.is_some()
    };
    // The folder of the project moves, and a link stays in its place.
    std::fs::write(w.core.path("api/long.txt"), "x\n".repeat(351)).unwrap();
    std::fs::rename(w.core.path("api"), w.core.path("moved")).unwrap();
    symlink(w.core.path("moved"), w.core.path("api")).unwrap();
    assert!(refused(w.core.path("api/long.txt")));
    assert!(refused(w.core.path("moved/long.txt")));
}

#[test]
fn refuses_subagents_with_the_text_of_the_user() {
    let mut w = Work::new();
    let text = Some("Ask me first".into());
    w.c.ok(Request::SetPrompt { origin: Origin::default(), key: "hooks.deny_agent".into(), text });
    for tool in ["Agent", "Task", "Workflow"] {
        let payload = json!({"tool_name": tool, "tool_input": {}, "cwd": w.core.path("api")});
        let request =
            Request::Hook { session: w.session.clone(), run: None, event: "PreToolUse".into(), payload };
        let Reply::Hook(HookOutput { stdout: Some(answer) }) = w.c.ask(request) else { panic!("{tool}") };
        assert_eq!(answer["hookSpecificOutput"]["permissionDecisionReason"], "Ask me first");
    }
}

#[test]
fn does_not_commit_old_files_that_it_cannot_show() {
    let mut w = Work::with(ProjectConfig { checks: vec![], auto_approve: true, ..Default::default() });
    for n in 0..1001 {
        w.write(&format!("api/old-{n}"), "");
    }
    w.start(FlowStart::Text("do X".into()));
    w.receives("do X");
    w.write("api/a.txt", "a\n");
    w.finishes("did X");
    w.proposes(&[("api", "feat: api")]);
    let flow = w.at(Stage::Approval);
    assert!(flow.reason.as_deref().unwrap().contains("too many files"), "{:?}", flow.reason);
    assert_eq!((flow.repos[0].files.len(), flow.repos[0].more_files), (1000, 2));
    let request = w.approval(&flow, Work::commits(&flow));
    assert!(w.c.error(request).contains("api: too many files"));
    assert_eq!(w.log("api").len(), 1);
    let all = Work::commits(&flow).into_iter().map(|c| RepoCommit { leave_out: vec![], ..c }).collect();
    let request = w.approval(&flow, all);
    w.c.ok(request);
    w.at(Stage::Clearing);
    assert_eq!(git(&w.core, "api", &["status", "--porcelain"]), "");
}

/// What the agents of a review ask for, and what the user knows of it.
#[test]
fn the_user_knows_what_the_review_did_not_open() {
    let checks = only(StepKind::Review);
    let mut w = changed(ProjectConfig { checks, auto_approve: true, ..Default::default() });
    let long: String = (0..2000).map(|n| format!("line {n}\n")).collect();
    w.write("api/src/long.txt", &long);
    w.write("api/Cargo.lock", "x\n");
    w.finishes("did X");
    let agent = w.runs("review");
    let brief = w.brief(&agent);
    assert!(brief.contains("bcode diff") && !brief.contains("git diff"), "{brief}");

    let (many, repos) = w.changes(&agent);
    let names: Vec<_> = repos.iter().flat_map(|r| r.files.iter().map(|f| f.path.as_str())).collect();
    assert_eq!((many, names), (true, vec!["Cargo.lock", "a.txt", "src/long.txt", "old.txt"]));
    // By any of its names.
    let api = w.core.path("api/a.txt");
    for name in ["api/a.txt", "./a.txt", api.to_str().unwrap()] {
        let parts = w.read_changes(&agent, &[name], None);
        assert_eq!((parts[0].file.as_str(), parts[0].parts), ("api/a.txt", 1));
        assert!(parts[0].text.ends_with("@@ -0,0 +1 @@\n+a\n"), "{parts:?}");
    }
    // Only what fits.
    let parts = w.read_changes(&agent, &["api/src/long.txt", "web/old.txt"], None);
    assert_eq!((parts.len(), parts[0].part, parts[0].parts), (1, 1, 2));
    let origin = Origin { agent: Some(agent.clone()), ..w.origin() };
    let mut error = |file: &str, part| {
        let files = vec![file.to_owned()];
        w.c.error(Request::ReadChanges { origin: origin.clone(), files, part })
    };
    assert!(error("nope.txt", None).contains("nope.txt is not one of the files that changed"));
    assert!(error("a.txt", Some(2)).contains("api/a.txt has 1 part"));
    // The user looking at something is not the review doing it.
    let request = Request::ReadChanges { origin: w.origin(), files: vec!["web/old.txt".into()], part: None };
    assert!(matches!(w.c.ask(request), Reply::Diff(_)));

    w.note(&agent, NoteKind::ResultOk, "fine");
    w.ends(&agent);
    w.proposes(&[("api", "feat: api"), ("web", "feat: web")]);
    let flow = w.at(Stage::Approval);
    assert_eq!(flow.checks[0].unread, ["api/src/long.txt", "web/old.txt"]);
    let reason = "The check \"review\" did not look at 2 of the files that changed.";
    assert_eq!((flow.checks[0].state, flow.reason.as_deref()), (CheckState::Passed, Some(reason)));
    assert_eq!((w.log("api").len(), w.log("web").len()), (1, 1));
}

#[test]
fn what_a_check_was_not_allowed_to_do_is_told() {
    let mut w = Work::new();
    w.core.script(
        "headless",
        r#"cat > /dev/null; wait_for "go-$BC_AGENT_ID"
echo '{"type":"result","result":"done","permission_denials":[{"tool_name":"Bash","tool_input":{"command":"make"}}]}'"#,
    );
    let checks = only(StepKind::Review);
    w.config(ProjectConfig { checks, auto_approve: true, messages: MessagesBy::User, ..Default::default() });
    w.start(FlowStart::Text("do X".into()));
    w.receives("do X");
    w.write("api/a.txt", "a\n");
    w.finishes("did X");
    w.passes("review");
    let flow = w.at(Stage::Approval);
    assert_eq!(flow.checks[0].denied, ["Bash: make"]);
    // Nobody wrote the message either.
    assert_eq!(flow.reason.as_deref(), Some("Write the commit message."));
}

#[test]
fn the_agent_that_writes_the_messages_has_all_it_needs() {
    let writer = AgentChoice { model: Some("sonnet".into()), ..AgentChoice::default() };
    let mut w = changed(ProjectConfig { checks: vec![], writer, ..Default::default() });
    let long: String = (0..2000).map(|n| format!("line {n}\n")).collect();
    w.write("api/long.txt", &long);
    w.write("api/yarn.lock", "secret\n");
    w.finishes("did X");
    let writer = w.writer();
    let brief = w.brief(&writer);
    for text in ["## api (", "- A a.txt +1 -0", "+a\n", "- A yarn.lock", "- first", "+two", "do X", "did X"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    assert!(brief.contains("… `bcode diff api/long.txt`") && !brief.contains("+secret"), "{brief}");
    assert!(brief.len() < 30_000, "{}", brief.len());
    assert_eq!(w.c.snapshot().agent(&writer).unwrap().model.as_deref(), Some("sonnet"));
}

#[test]
fn the_review_of_a_round_replaces_the_one_before() {
    let config = ProjectConfig { checks: vec![], ..Default::default() };
    let mut w = changed(config);
    w.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
    let ready = |w: &mut Work, review: Option<String>| {
        w.c.ask(Request::Ready { origin: w.origin(), summary: "did X".into(), review })
    };
    assert!(matches!(ready(&mut w, Some("- check the retry".into())), Reply::Ready { .. }));
    assert_eq!(w.flow().review.as_deref(), Some("- check the retry"));
    let refused = ready(&mut w, Some("x".repeat(REVIEW_MAX + 1)));
    assert!(matches!(refused, Reply::Error(_)), "{refused:?}");
    assert_eq!(w.flow().review.as_deref(), Some("- check the retry"));
    assert!(matches!(ready(&mut w, None), Reply::Ready { .. }));
    assert_eq!(w.flow().review, None);
}

#[test]
fn the_session_can_propose_the_messages() {
    let config = ProjectConfig { checks: vec![], messages: MessagesBy::Session, ..Default::default() };
    let mut w = changed(config);
    w.write("web/.gitignore", "x\n");
    w.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
    let ready = |w: &mut Work| match w.c.ask(Request::Ready {
        origin: w.origin(),
        summary: "did X".into(),
        review: None,
    }) {
        Reply::Ready { missing, .. } => missing,
        other => panic!("{other:?}"),
    };
    assert_eq!(ready(&mut w), ["api", "web"]);
    let propose = |w: &mut Work, repo: &str, message: &str| {
        let (origin, repo) = (w.origin(), Some(repo.into()));
        w.c.ask(Request::Propose { origin, repo, message: message.into() })
    };
    let refused = propose(&mut w, "api", "feat: x\n\nCo-Authored-By: Claude <a@b.c>");
    assert!(matches!(refused, Reply::Error(_)), "{refused:?}");
    assert!(matches!(propose(&mut w, "api", "feat: api"), Reply::Ok));
    assert_eq!(ready(&mut w), ["web"]);
    w.hook("Stop", json!({}));
    let flow = w.at(Stage::Approval);
    let reason = "Write the commit message: the session did not propose one.";
    assert_eq!(flow.reason.as_deref(), Some(reason));
    let messages: Vec<_> = flow.repos.iter().map(|repo| repo.message.as_str()).collect();
    assert_eq!(messages, ["feat: api", ""]);
    assert!(!w.c.snapshot().agents.iter().any(|agent| agent.role == "commit"));
    let late = propose(&mut w, "web", "feat: web");
    assert!(matches!(&late, Reply::Error(e) if e.contains("too late")), "{late:?}");

    // What it said before still counts.
    let revision = flow.revision;
    w.c.ok(Request::Reject { flow: w.session.clone(), revision, feedback: "more".into() });
    w.receives("more");
    assert!(matches!(propose(&mut w, "web", "feat: web"), Reply::Ok));
    w.finishes("did more");
    let flow = w.at(Stage::Approval);
    assert_eq!((flow.reason, flow.repos[0].message.as_str()), (None, "feat: api"));
    w.approves();
    w.at(Stage::Clearing);
    assert_eq!((w.log("api")[0].as_str(), w.log("web")[0].as_str()), ("feat: api", "feat: web"));
}

#[test]
fn each_task_comes_with_its_own_memories() {
    let mut w = Work::with(ProjectConfig { checks: vec![], ..Default::default() });
    let changes = json!({"memory": {"enabled": true, "extract": false, "model_search": false}});
    assert!(matches!(
        w.c.ask(Request::ChangeSettings { origin: Origin::default(), changes }),
        Reply::Settings(_)
    ));
    for title in ["Invoices use cents", "Login needs tokens"] {
        let draft =
            MemoryDraft { title: title.into(), content: format!("{title} always."), ..Default::default() };
        let origin = Origin { directory: w.core.path("api"), ..Origin::default() };
        let action = MemoryAction::Add { draft, pinned: false };
        assert!(matches!(w.c.ask(Request::Memory { origin, action }), Reply::Memory(_)));
    }
    let has = |text: &str| (text.contains("Invoices use cents"), text.contains("Login needs tokens"));
    w.queue("invoices");
    w.queue("login");
    w.start(FlowStart::Next);
    w.typed("invoices");
    assert_eq!(has(&w.told("UserPromptSubmit", json!({"prompt": "invoices"}))), (true, false));
    assert_eq!(w.told("UserPromptSubmit", json!({"prompt": "login too"})), "", "it is not our message");

    w.write("api/src/new.txt", "new\n");
    w.finishes("did it");
    w.proposes(&[("api", "feat: add new")]);
    w.approves();
    w.at(Stage::Clearing);
    w.typed("/clear");
    assert_eq!(w.told("SessionStart", json!({"source": "clear"})), "", "the next task is about to come");
    w.typed("login");
    assert_eq!(has(&w.told("UserPromptSubmit", json!({"prompt": "login"}))), (false, true));

    w.write("api/src/newer.txt", "new\n");
    w.finishes("did it too");
    w.proposes(&[("api", "feat: add newer")]);
    w.approves();
    w.at(Stage::Clearing);
    let recent = w.told("SessionStart", json!({"source": "clear"}));
    assert_eq!(has(&recent), (true, true), "nothing else is coming");
    w.closed();
    w.start(FlowStart::Text("invoices again".into()));
    w.typed("invoices again");
    assert_eq!(w.told("UserPromptSubmit", json!({"prompt": "invoices again"})), "", "it has them already");
}

/// The model of the memory waits for the file `go`, and picks the one about the login.
const PICKS_LOGIN: &str = r#"
case "$*" in *--no-session-persistence*) ;; *) exit 1 ;; esac
n=$(grep -F '| Login needs tokens' | sed 's/ .*//')
echo x >> "$BC_HOME/asked"
wait_for go
printf '{"result": "{\\"ids\\": [%s]}", "total_cost_usd": 0.001}' "$n"
"#;

fn with_a_model() -> Work {
    let mut w = Work::with(ProjectConfig { checks: vec![], ..Default::default() });
    w.core.script("headless", PICKS_LOGIN);
    let changes = json!({"memory": {"enabled": true, "extract": false, "model_search": true}});
    w.c.ask(Request::ChangeSettings { origin: Origin::default(), changes });
    for title in ["Invoices use cents", "Login needs tokens"] {
        let draft = MemoryDraft { title: title.into(), content: "Always.".into(), ..Default::default() };
        let origin = Origin { directory: w.core.path("api"), ..Origin::default() };
        w.c.ask(Request::Memory { origin, action: MemoryAction::Add { draft, pinned: false } });
    }
    w
}

#[test]
fn a_task_comes_with_what_the_model_chose_before() {
    let mut w = with_a_model();
    w.core.touch("go");
    let task = "The users cannot enter any more. Find out why.";
    w.start(FlowStart::Text(task.into()));
    w.typed(task);
    assert_eq!(w.core.read("asked"), "x");
    let told = w.told("UserPromptSubmit", json!({"prompt": task}));
    assert!(told.contains("Login needs tokens") && !told.contains("Invoices"), "{told}");
    assert_eq!(w.core.read("asked"), "x", "the hook asks nobody");
}

#[test]
fn a_task_does_not_wait_for_a_slow_model() {
    let mut w = with_a_model();
    let task = "The users cannot enter any more. The invoices use cents.";
    w.start(FlowStart::Text(task.into()));
    w.typed(task);
    let told = w.told("UserPromptSubmit", json!({"prompt": task}));
    assert!(told.contains("Invoices use cents") && !told.contains("Login"), "{told}");
    w.core.touch("go");
}

#[test]
fn how_the_checks_went_is_known_by_role_and_by_version() {
    let mut w = changed(ProjectConfig { checks: only(StepKind::Review), ..Default::default() });
    w.finishes("did X");
    w.fails("review", "api/a.txt:1 it is wrong");
    w.at(Stage::Fixing);
    w.receives("it is wrong");
    w.finishes("fixed X");
    w.passes("review");
    w.at(Stage::Drafting);
    let mut checks = |by, key: &str| {
        let Reply::Usage(report) = w.c.ask(Request::Usage { filter: UsageFilter::default(), by }) else {
            panic!("no report")
        };
        report.rows.into_iter().find(|row| row.key.as_deref() == Some(key)).and_then(|row| row.checks)
    };
    // The review that failed opened nothing of the two files.
    let went = CheckCounts { runs: 2, failed: 1, tasks: 1, rounds: 1, unread: 2, denied: 0 };
    assert_eq!(checks(UsageBy::Role, "review"), Some(went));
    assert_eq!(checks(UsageBy::Version, env!("CARGO_PKG_VERSION")), Some(went));
    assert_eq!(checks(UsageBy::Project, "1"), None);
}

/// A shell that the session started and that still runs when its turn ends.
fn background(description: &str) -> Value {
    json!({"background_tasks": [{"id": "t1", "type": "shell", "status": "running", "description": description}]})
}

/// The state of the session, and what the flow is at.
fn live(w: &mut Work) -> Activity {
    w.c.snapshot().session(&w.session).unwrap().live.state
}

#[test]
fn a_turn_that_ends_with_background_work_waits_for_it() {
    let mut w = Work::new();
    w.write("api/src/new.txt", "new\n");
    w.queue("task one");
    w.start(FlowStart::Next);

    // The turn ends while the integration run goes on: no error, no round.
    let mut stop = background("integration run");
    stop["last_assistant_message"] = json!("The run is missing; I close it when it finishes.");
    w.hook("Stop", stop);
    assert_eq!(live(&mut w), Activity::Background);
    let flow = w.flow();
    assert_eq!((flow.stage, flow.round, flow.checks.is_empty()), (Stage::Working, 0, true));
    assert!(
        w.c.snapshot()
            .session(&w.session)
            .unwrap()
            .live
            .message
            .clone()
            .unwrap_or_default()
            .contains("integration run")
    );

    // The run ends and Claude Code starts a new turn, which ends normally.
    w.hook("UserPromptSubmit", json!({"prompt": "the run passed"}));
    assert_eq!(live(&mut w), Activity::Working);
    w.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
    w.ready("did one");
    w.hook("Stop", json!({"last_assistant_message": "did one"}));
    assert_eq!(live(&mut w), Activity::Waiting);
    w.runs("review");
}

#[test]
fn an_explicit_ready_goes_on_with_a_background_shell_still_running() {
    let mut w = Work::new();
    w.write("api/src/new.txt", "new\n");
    w.queue("task one");
    w.start(FlowStart::Next);
    w.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
    w.ready("did one");
    // The dev server never ends, but the agent said that it is done.
    w.hook("Stop", background("dev server"));
    assert_eq!(live(&mut w), Activity::Waiting);
    w.runs("review");
}

#[test]
fn a_session_that_waits_for_background_work_can_be_talked_to_and_finish() {
    let mut w = Work::new();
    w.write("api/src/new.txt", "new\n");
    w.queue("task one");
    w.start(FlowStart::Next);
    w.receives("task one");
    w.hook("Stop", background("dev server"));
    assert_eq!(live(&mut w), Activity::Background);
    // The user writes to it: the turn goes on, and the agent can say that it is done.
    w.hook("UserPromptSubmit", json!({"prompt": "where are we?"}));
    assert_eq!((w.flow().stage, live(&mut w)), (Stage::Working, Activity::Working));
    w.hook("Stop", background("dev server"));
    assert_eq!(live(&mut w), Activity::Background);
    w.hook("PreToolUse", json!({"tool_name": "Bash", "tool_input": {"command": "bcode ready"}}));
    w.ready("did one");
    w.hook("Stop", background("dev server"));
    w.runs("review");
}

#[test]
fn a_stop_without_the_list_ends_the_turn_as_before() {
    let mut w = Work::new();
    w.write("api/src/new.txt", "new\n");
    w.queue("task one");
    w.start(FlowStart::Next);
    w.receives("task one");
    // Older Claude Code versions send no list: the turn ended without a word.
    w.hook("Stop", json!({"last_assistant_message": "still working", "background_tasks": []}));
    assert_eq!(live(&mut w), Activity::Waiting);
    w.at(Stage::Stopped);
}
