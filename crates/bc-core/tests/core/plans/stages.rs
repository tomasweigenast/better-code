//! A stage from its worktrees to its commits.

use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use super::*;

impl Work {
    /// The session of a stage, once it is ready.
    #[track_caller]
    fn session(&mut self, stage: &str) -> Session {
        let of = PlanRef::stage(&self.plan, stage);
        let is_it = |s: &&Session| s.plan.as_ref() == Some(&of) && s.running();
        let session = self.until(|s| s.sessions.iter().find(is_it).cloned());
        self.c.wait_text(&session.id, "ready");
        self.c.hook(&session.id, "SessionStart", json!({"source": "startup"}));
        session
    }

    #[track_caller]
    fn typed(&self, text: &str) {
        let end = Instant::now() + WAIT;
        loop {
            let input = fs::read(self.core.path("input")).unwrap_or_default();
            let input = String::from_utf8_lossy(&input).into_owned();
            if input.contains(text) {
                return;
            }
            assert!(Instant::now() < end, "no {text:?} in {input:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn receives(&mut self, session: &Session, text: &str) {
        self.typed(text);
        self.c.hook(&session.id, "UserPromptSubmit", json!({"prompt": text}));
    }

    fn ends_turn(&mut self, session: &Session, summary: &str) {
        let origin = Origin { session: Some(session.id.clone()), ..Origin::default() };
        self.is_ready(origin, summary);
        self.c.hook(&session.id, "Stop", json!({"last_assistant_message": summary}));
    }

    fn hook(&mut self, agent: &Agent, event: &str, tool: &str, input: Value) -> Option<String> {
        let payload = json!({"tool_name": tool, "tool_input": input, "cwd": agent.cwd});
        let hook = Request::AgentHook { agent: agent.id.clone(), event: event.into(), payload };
        match self.c.ask(hook) {
            Reply::Hook(HookOutput { stdout }) => stdout.map(|out| out.to_string()),
            other => panic!("{other:?}"),
        }
    }

    fn propose(agent: &Agent, repo: Option<&str>, message: &str) -> Request {
        let repo = repo.map(str::to_owned);
        Request::Propose { origin: Work::by(agent), repo, message: message.into() }
    }

    fn switch(&self, stage: &str, to: StageSwitch) -> Request {
        let (origin, plan) = (self.origin(), self.plan.clone());
        Request::SwitchStage { origin, plan, stage: stage.into(), to }
    }

    fn diff(&mut self, stage: &str, repo: &str, path: Option<&str>) -> String {
        let (plan, path) = (self.plan.clone(), path.map(str::to_owned));
        match self.c.ask(Request::StageDiff { plan, stage: stage.into(), repo: repo.into(), path }) {
            Reply::Text(diff) => diff,
            other => panic!("{other:?}"),
        }
    }
}

const ONE: &str = "stages: [{id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}]\n";

#[test]
fn a_session_does_a_stage() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: session, model: opus, effort: high, checks: [tests], permission_mode: plan}
finish: [commit]
stages:
  - id: both
    prompt: do both
    folders: [web, api]
    commit: {message: 'feat: both', messages: {web: 'feat: web'}}
",
    );
    let session = w.session("both");
    assert_eq!((session.cwd.clone(), session.name.as_deref()), (w.tree("both", "web"), Some("orders/both")));
    let args = w.core.claude_runs().join("\n");
    let api = w.tree("both", "api").display().to_string();
    for text in ["--model opus", "--effort high", "--permission-mode plan", &api] {
        assert!(args.contains(text), "no {text:?} in {args}");
    }
    w.receives(&session, "do both");
    // What another stage says is seen, and `bcode diff` works in a worktree.
    w.change("both", &[("api/new.txt", "new\n"), ("web/new.txt", "new\n")]);
    let origin = Origin { directory: w.tree("both", "api/src"), ..Origin::default() };
    match w.c.ask(Request::Changes { origin }) {
        Reply::Changes { many: true, repos, .. } => {
            let files: Vec<_> = repos.iter().flat_map(|r| &r.files).map(|f| f.path.as_str()).collect();
            assert_eq!(files, ["new.txt", "new.txt"]);
        }
        other => panic!("{other:?}"),
    }
    w.ends_turn(&session, "did both");
    w.checks("both", "tests", false);
    w.typed("tests found a bug");
    w.receives(&session, "tests found a bug");
    w.change("both", &[("api/new.txt", "better\n")]);
    w.ends_turn(&session, "corrected it");
    w.checks("both", "tests", true);
    let plan = w.is_done();
    let stage = &plan.stages[0];
    assert_eq!(stage.session.as_ref(), Some(&session.id));
    assert_eq!(w.log("api", "wip/orders-both"), ["feat: both", "first"]);
    assert_eq!(w.log("web", "wip/orders-both"), ["feat: web", "first"]);
    w.until(|s| s.session(&session.id).filter(|s| !s.running()).cloned());
    assert!(w.diff("both", "api", None).contains("+better"));
}

#[test]
fn a_session_that_ended_comes_back_with_its_conversation() {
    let mut w = Work::new();
    w.start(&format!("name: orders\ndefaults: {{executor: session, checks: []}}\nfinish: [commit]\n{ONE}"));
    let session = w.session("endpoint");
    w.receives(&session, "do the endpoint");
    w.change("endpoint", &[("api/new.txt", "new\n")]);
    // Claude saves it.
    let conversation = format!("claude/projects/x/{}.jsonl", session.claude_id.as_ref().unwrap());
    w.write(&conversation, "");
    w.c.ok(Request::Kill { session: session.id.clone() });
    let stage = w.stage("endpoint", StageStatus::Interrupted);
    assert!(stage.error.is_some(), "{stage:?}");
    w.c.ok(w.retry(Some("endpoint")));
    let again = w.session("endpoint");
    assert_eq!((&again.id, &again.claude_id), (&session.id, &session.claude_id));
    w.stage("endpoint", StageStatus::Running);
    let runs = w.core.claude_runs();
    assert!(runs.last().unwrap().contains("--resume"), "{runs:?}");
    w.receives(&again, "Your turn was cut");
    w.ends_turn(&again, "did it");
    w.is_done();
    assert_eq!(w.log("api", "wip/orders-endpoint"), ["feat: endpoint", "first"]);
}

#[test]
fn an_agent_corrects_what_the_checks_find() {
    let mut w = Work::new();
    w.start(&format!(
        "name: orders\ndefaults: {{executor: headless, checks: [tests]}}\nfinish: [commit]\n{ONE}"
    ));
    let first = w.does("endpoint", &[("api/new.txt", "new\n")]);
    assert!(w.brief(&first).contains("Tests: an independent tests agent"));
    w.checks("endpoint", "tests", false);
    let second = w.next(&first);
    let brief = w.brief(&second);
    for text in ["tests found a bug", "did endpoint", "do the endpoint", "bcode ready"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    w.change("endpoint", &[("api/new.txt", "better\n")]);
    w.finishes(&second, "corrected it");
    w.checks("endpoint", "tests", true);
    w.is_done();
    assert_eq!(w.show("api", "wip/orders-endpoint:new.txt"), "better");
    let agents = Request::PlanAgents { plan: w.plan.clone(), stage: Some("endpoint".into()) };
    let Reply::Agents(agents) = w.c.ask(agents) else { panic!("no agents") };
    let roles: Vec<_> = agents.iter().map(|agent| agent.role.as_str()).collect();
    assert_eq!(roles, ["implement", "tests", "implement", "tests"]);
}

#[test]
fn an_agent_that_forgets_to_say_it_is_asked_once() {
    let mut w = Work::new();
    w.start(&format!("name: orders\nfinish: [commit]\n{ONE}"));
    let first = w.worker("endpoint", "implement");
    w.change("endpoint", &[("api/new.txt", "new\n")]);
    w.ends(&first);
    let second = w.next(&first);
    let brief = w.brief(&second);
    assert!(brief.contains("left half done") && brief.contains("api/new.txt"), "{brief}");
    w.ends(&second);
    let stage = w.stage("endpoint", StageStatus::Interrupted);
    assert!(stage.error.unwrap().contains("ended twice"));
    w.c.ok(w.retry(Some("endpoint")));
    let third = w.worker("endpoint", "implement");
    w.finishes(&third, "did it");
    w.is_done();
}

#[test]
fn a_commit_that_fails_is_tried_again() {
    let mut w = Work::new();
    let hook = w.core.path("api/.git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\necho 'the linter fails' >&2; exit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    w.start(&format!(
        "name: orders\ndefaults: {{executor: headless, checks: [], on_done: ask}}\nfinish: [commit]\n{ONE}"
    ));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let flow = w.approval("endpoint");
    assert_eq!(flow.repos[0].message, "feat: endpoint");
    w.c.ok(Work::approve(&flow));
    let id = flow.id.clone();
    let failed = w.until(|s| {
        s.flow(&id).filter(|f| f.stage == Stage::Approval && f.revision != flow.revision).cloned()
    });
    assert!(failed.reason.as_ref().unwrap().contains("the linter fails"), "{failed:?}");
    fs::remove_file(hook).unwrap();
    w.c.ok(Work::approve(&failed));
    w.is_done();
    assert_eq!(w.log("api", "wip/orders-endpoint"), ["feat: endpoint", "first"]);
}

#[test]
fn the_user_sends_the_work_back() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: headless, checks: [], on_done: ask}
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: together, kind: checkpoint, depends_on: [endpoint], checks: [tests]}
  - {id: page, prompt: do the page, depends_on: [together]}
",
    );
    let reject = |flow: &Flow, feedback: &str| Request::Reject {
        flow: flow.id.clone(),
        revision: flow.revision,
        feedback: feedback.into(),
    };
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let flow = w.approval("endpoint");
    w.c.ok(reject(&flow, "call it x"));
    let agent = w.worker("endpoint", "implement");
    assert!(w.brief(&agent).contains("call it x"));
    w.finishes(&agent, "called it x");
    let flow = w.approval("endpoint");
    w.c.ok(Work::approve(&flow));
    w.checks("together", "tests", true);
    // Nobody can correct a checkpoint.
    let flow = w.approval("together");
    w.c.ok(reject(&flow, "it is slow"));
    let stage = w.stage("together", StageStatus::Failed);
    assert_eq!(stage.error.as_deref(), Some("it is slow"));
    w.stage("page", StageStatus::Blocked);
    w.c.ok(w.retry(Some("together")));
    w.checks("together", "tests", true);
    let flow = w.approval("together");
    w.c.ok(Work::approve(&flow));
    w.stage("page", StageStatus::Running);
}

#[test]
fn a_plan_that_is_cancelled_goes_on_where_it_was() {
    let mut w = Work::new();
    w.start(
        "name: orders
finish: [commit]
max_parallel: 1
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, folders: [web], commit: {message: 'feat: page'}}
",
    );
    let agent = w.worker("endpoint", "implement");
    assert_eq!(w.stage("page", StageStatus::Pending).attempt, 0, "one at a time");
    w.change("endpoint", &[("api/new.txt", "new\n")]);
    w.c.ok(w.cancel(None));
    let id = agent.id.clone();
    w.until(|s| s.agent(&id).filter(|a| !a.active()).cloned());
    let plan = w.wait(|plan| plan.status == PlanStatus::Stopped);
    assert_eq!(plan.stages[0].status, StageStatus::Cancelled);
    let late = w.c.error(Request::Ready { origin: Work::by(&agent), summary: "did it".into(), review: None });
    assert!(late.contains("stopped"), "{late}");

    w.c.ok(w.start_again());
    let again = w.worker("endpoint", "implement");
    assert!(w.brief(&again).contains("api/new.txt"), "with what there was");
    // Only that one now.
    w.c.ok(w.cancel(Some("endpoint")));
    // It takes a moment to end, and it would pass for the one of the retry.
    let id = again.id.clone();
    w.until(|s| s.agent(&id).filter(|a| !a.active()).cloned());
    let page = w.worker("page", "implement");
    w.c.ok(w.retry(Some("endpoint")));
    w.change("page", &[("web/new.txt", "new\n")]);
    w.finishes(&page, "did page");
    let again = w.worker("endpoint", "implement");
    w.finishes(&again, "did it");
    w.is_done();
    assert_eq!(w.log("api", "wip/orders-endpoint"), ["feat: endpoint", "first"]);
}

#[test]
fn another_agent_goes_on_with_a_stage() {
    let mut w = Work::new();
    w.start(&format!("name: orders\ndefaults: {{executor: session, checks: []}}\nfinish: [commit]\n{ONE}"));
    let session = w.session("endpoint");
    w.receives(&session, "do the endpoint");
    w.change("endpoint", &[("api/new.txt", "new\n")]);
    let choice = AgentChoice { model: Some("haiku".into()), ..AgentChoice::default() };
    let to = StageSwitch { executor: Some(Executor::Headless), agent: choice };
    w.c.ok(w.switch("endpoint", to.clone()));
    let agent = w.worker("endpoint", "implement");
    assert_eq!(agent.model.as_deref(), Some("haiku"));
    assert!(w.brief(&agent).contains("api/new.txt"));
    assert!(!w.c.snapshot().session(&session.id).unwrap().running());
    // From one agent to another.
    let opus = StageSwitch { agent: AgentChoice { model: Some("opus".into()), ..to.agent }, ..to };
    w.c.ok(w.switch("endpoint", opus));
    let id = agent.id.clone();
    w.until(|s| s.agent(&id).filter(|a| !a.active()).cloned());
    let agent = w.worker("endpoint", "implement");
    assert_eq!(agent.model.as_deref(), Some("opus"));
    let back = StageSwitch { executor: Some(Executor::Session), ..StageSwitch::default() };
    w.c.ok(w.switch("endpoint", back));
    let session = w.session("endpoint");
    w.receives(&session, "half done");
    w.ends_turn(&session, "did it");
    w.is_done();
    assert_eq!(w.show("api", "wip/orders-endpoint:new.txt"), "new");
}

#[test]
fn the_review_has_to_open_everything() {
    let mut w = Work::new();
    w.start(&format!(
        "name: orders\ndefaults: {{executor: headless, checks: [review]}}\nfinish: [commit]\n{ONE}"
    ));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    w.checks("endpoint", "review", true);
    let flow = w.approval("endpoint");
    let reason = flow.reason.unwrap();
    assert!(reason.contains("did not look at"), "{reason}");
}

#[test]
fn an_agent_cannot_write_out_of_its_folders() {
    let mut w = Work::new();
    w.start("name: orders\nfinish: [commit]\nstages: [{id: lib, prompt: do it, folders: [src], commit: {message: 'feat: lib'}}]\n");
    let agent = w.worker("lib", "implement");
    assert_eq!(agent.cwd, w.tree("lib", "api/src"));
    let file = |path: PathBuf| json!({"file_path": path});
    let inside = file(w.tree("lib", "api/src/new.txt"));
    assert_eq!(w.hook(&agent, "PreToolUse", "Write", inside), None);
    for path in [w.tree("lib", "api/old.txt"), w.core.path("api/src/lib.txt"), w.core.path("bc.db")] {
        let denied = w.hook(&agent, "PreToolUse", "Edit", file(path.clone()));
        assert!(denied.is_some_and(|out| out.contains("deny")), "{}", path.display());
    }
    let bash = |command: &str| json!({"command": command});
    let commit = bash("git commit -m 'feat: x' -m 'Generated with Claude Code'");
    let denied = w.hook(&agent, "PreToolUse", "Bash", commit).unwrap();
    assert!(denied.contains("deny") && denied.contains("The message says "), "{denied}");
    let branch = bash("gh pr create --head claude/orders --title x");
    let denied = w.hook(&agent, "PreToolUse", "Bash", branch).unwrap();
    assert!(denied.contains("deny") && denied.contains("The branch name says "), "{denied}");
    assert_eq!(w.hook(&agent, "PreToolUse", "Bash", bash("git commit -m 'feat: x'")), None);

    // A command can do it, but the user is told.
    let command = bash(&format!("echo x > {}", w.core.path("web/old.txt").display()));
    assert_eq!(w.hook(&agent, "PreToolUse", "Bash", command.clone()), None);
    w.write("web/old.txt", "x\n");
    assert_eq!(w.hook(&agent, "PostToolUse", "Bash", command), None);
    let warned = |stage: &PlanStage| stage.warnings.iter().any(|warning| warning.contains("old.txt"));
    w.wait(|plan| warned(&plan.stages[0]));
    w.change("lib", &[("api/src/new.txt", "new\n"), ("api/outside.txt", "x\n")]);
    w.finishes(&agent, "did it");
    let plan = w.is_done();
    let warnings = plan.stages[0].warnings.join("\n");
    assert!(warnings.contains("out of its folders: api/outside.txt"), "{warnings}");
}

/// It edits a file, and only ends when the test says so.
const EDITS: &str = r#"(cat; echo) > "$BC_HOME/tmp-$BC_AGENT_ID"; mv "$BC_HOME/tmp-$BC_AGENT_ID" "$BC_HOME/brief-$BC_AGENT_ID"
wait_for "edit-$BC_AGENT_ID"; echo new > new.txt
line '{"type":"tool_use","id":"e","name":"Write","input":{"file_path":"new.txt"}}'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"e","content":"ok"}]}}'
wait_for "go-$BC_AGENT_ID"; answer done"#;

#[test]
fn a_plan_check_rejects_whole_reads_in_its_worktree() {
    let mut w = Work::new();
    w.start(&format!(
        "name: orders\ndefaults: {{executor: headless, checks: [tests]}}\nfinish: [commit]\n{ONE}"
    ));
    let implementer = w.worker("endpoint", "implement");
    w.change("endpoint", &[("api/long.txt", &"x\n".repeat(351))]);
    w.finishes(&implementer, "added the endpoint");

    let tests = w.worker("endpoint", "tests");
    let settings = w.core.agent_settings(&tests.id);
    let matcher = settings.pointer("/hooks/PreToolUse/0/matcher").unwrap().as_str().unwrap();
    for tool in ["Read", "Bash", "Write"] {
        assert!(matcher.split('|').any(|part| part == tool), "{matcher}");
    }
    let command = json!({"command": "cat long.txt"});
    let denied = w.hook(&tests, "PreToolUse", "Bash", command).unwrap();
    assert!(denied.contains("long.txt, more than 350 lines"), "{denied}");
    w.ends(&tests);
}

#[test]
fn an_agent_whose_hook_does_not_run_is_stopped() {
    let mut w = Work::new();
    w.core.script("headless", EDITS);
    w.start(&format!("name: orders\nfinish: [commit]\n{ONE}"));
    let agent = w.worker("endpoint", "implement");
    let read = json!({"file_path": "old.txt"});
    assert_eq!(w.hook(&agent, "PreToolUse", "Read", read), None);
    w.core.touch(&format!("edit-{}", agent.id));
    let stage = w.stage("endpoint", StageStatus::Failed);
    assert!(stage.error.as_ref().is_some_and(|e| e.contains("did not run the hook")), "{stage:?}");
    assert_eq!(fs::read_to_string(w.tree("endpoint", "api/new.txt")).unwrap(), "new\n");
    assert!(w.diff("endpoint", "api", None).contains("+new"), "what it changed is shown");

    // With the hook, it goes on.
    w.c.ok(w.retry(Some("endpoint")));
    let agent = w.worker("endpoint", "implement");
    let file = json!({"file_path": agent.cwd.join("new.txt")});
    assert_eq!(w.hook(&agent, "PreToolUse", "Write", file), None);
    w.core.touch(&format!("edit-{}", agent.id));
    w.finishes(&agent, "did it");
    w.is_done();
}

#[test]
fn a_link_does_not_hide_what_is_ours() {
    use std::os::unix::fs::symlink;
    let mut w = Work::new();
    w.start(&format!("name: orders\nfinish: [commit]\n{ONE}"));
    let agent = w.worker("endpoint", "implement");
    let tree = w.tree("endpoint", "api");
    symlink(tree.join("old.txt"), tree.join("plan.yml")).unwrap();
    let link = w.core.path("link");
    symlink(&tree, &link).unwrap();
    let mut write = |path: PathBuf| w.hook(&agent, "PreToolUse", "Write", json!({"file_path": path}));
    assert_eq!(write(tree.join("old.txt")), None);
    let (plan, home) = (write(tree.join("plan.yml")), write(link.join("old.txt")));
    assert!(plan.is_some_and(|out| out.contains("deny")), "a plan, although it is a link");
    assert!(home.is_some_and(|out| out.contains("deny")), "by a link in our home");
}

#[test]
fn the_session_of_a_stage_cannot_use_subagents() {
    let mut w = Work::new();
    w.start(&format!("name: orders\ndefaults: {{executor: session, checks: []}}\nfinish: [commit]\n{ONE}"));
    let session = w.session("endpoint");
    for tool in ["Agent", "Task", "Workflow"] {
        let payload = json!({"tool_name": tool, "tool_input": {"prompt": "x"}, "cwd": session.cwd});
        let event = "PreToolUse".into();
        let request = Request::Hook { session: session.id.clone(), run: None, event, payload };
        let Reply::Hook(HookOutput { stdout: Some(answer) }) = w.c.ask(request) else { panic!("{tool}") };
        let answer = &answer["hookSpecificOutput"];
        assert_eq!(answer["permissionDecision"], "deny");
        let reason = answer["permissionDecisionReason"].as_str().unwrap();
        assert!(
            reason.starts_with("Native subagents (the Agent and Workflow tools) are disabled"),
            "{tool}: {reason}"
        );
    }
}

/// What the session of a stage asks an agent for.
fn delegated(w: &Work, session: &Session, role: &str, notify: bool) -> Request {
    let session = Some(session.id.clone());
    let origin = Origin { session, directory: w.tree("endpoint", "api"), ..Origin::default() };
    let choice = AgentChoice::default();
    Request::StartAgent(StartAgent {
        origin,
        role: role.into(),
        brief: "help".into(),
        files: vec![],
        choice,
        notify,
    })
}

#[test]
fn what_the_session_of_a_stage_delegates_is_of_the_stage() {
    let mut w = Work::new();
    w.start(&format!("name: orders\ndefaults: {{executor: session, checks: []}}\nfinish: [commit]\n{ONE}"));
    let session = w.session("endpoint");
    let helper = w.c.agent(delegated(&w, &session, "implement", false));
    assert_eq!(helper.plan, Some(PlanRef::stage(&w.plan, "endpoint")));
    assert_eq!(helper.session.as_ref(), Some(&session.id));
    let listed = |w: &mut Work| {
        let request = Request::PlanAgents { plan: w.plan.clone(), stage: Some("endpoint".into()) };
        let Reply::Agents(agents) = w.c.ask(request) else { panic!() };
        agents.into_iter().map(|agent| (agent.id.clone(), agent.active())).collect::<Vec<_>>()
    };
    assert_eq!(listed(&mut w), [(helper.id.clone(), true)]);

    // It works where the stage does, and nowhere else.
    let file = |path: PathBuf| json!({"file_path": path});
    let inside = file(w.tree("endpoint", "api/new.txt"));
    assert_eq!(w.hook(&helper, "PreToolUse", "Write", inside), None);
    let outside = file(w.core.path("api/old.txt"));
    assert!(w.hook(&helper, "PreToolUse", "Write", outside).is_some_and(|out| out.contains("deny")));

    w.ends(&helper);
    let id = helper.id.clone();
    w.until(|s| s.agent(&id).filter(|agent| !agent.active()).cloned());
    assert_eq!(listed(&mut w), [(helper.id, false)]);
}

#[test]
fn a_stage_waits_for_the_agents_that_tell_its_session() {
    let mut w = Work::new();
    w.start(&format!("name: orders\ndefaults: {{executor: session, checks: []}}\nfinish: [commit]\n{ONE}"));
    let session = w.session("endpoint");
    w.receives(&session, "do the endpoint");
    let helper = w.c.agent(delegated(&w, &session, "implement", true));
    // It ends its turn without saying that it is ready.
    w.c.hook(&session.id, "Stop", json!({}));
    let waits = w.c.wait_session(&session.id, |s| s.live.state == Activity::Background);
    assert!(waits.live.message.is_some_and(|told| told.contains(&helper.id)));
    w.stage("endpoint", StageStatus::Running);

    w.ends(&helper);
    w.typed(&format!("Agent {} (implement", helper.id));
    w.stage("endpoint", StageStatus::Running);
    w.change("endpoint", &[("api/new.txt", "new\n")]);
    w.ends_turn(&session, "did it");
    w.is_done();
}

#[test]
fn an_agent_writes_the_messages_that_the_plan_does_not_say() {
    let mut w = Work::new();
    w.start(
        "name: orders
finish: [commit]
stages: [{id: both, prompt: do both, folders: [api, web], commit: {messages: {api: 'feat: api'}}}]
",
    );
    w.does("both", &[("api/new.txt", "new\n"), ("web/new.txt", "new\n")]);
    let writer = w.worker("both", "commit");
    let bad =
        Work::propose(&writer, Some("web"), "feat: web\n\nCo-authored-by: Claude <noreply@anthropic.com>");
    assert!(w.c.error(bad).contains("Co-authored-by"));
    w.c.ok(Work::propose(&writer, Some("web"), "feat: web"));
    w.ends(&writer);
    w.is_done();
    assert_eq!(w.log("api", "wip/orders-both"), ["feat: api", "first"]);
    assert_eq!(w.log("web", "wip/orders-both"), ["feat: web", "first"]);
}

/// Turns the plan's default on or off, as the About panel of the app does.
fn set_wait_for_ok(w: &mut Work, on: bool) {
    let plan = w.c.snapshot().plans.into_iter().find(|plan| plan.id == w.plan).unwrap();
    let mut settings = PlanSettings::from(&plan.spec);
    settings.defaults.on_done = Some(if on { OnDone::Ask } else { OnDone::Auto });
    let request =
        Request::EditPlan { origin: Origin::default(), plan: w.plan.clone(), settings: Box::new(settings) };
    match w.c.ask(request) {
        Reply::Plan(_) => {}
        other => panic!("{other:?}"),
    }
}

/// Turning the default on reaches a stage that is already running: it waits
/// for the OK when its checks end, and so do the stages that have not begun.
#[test]
fn turning_wait_for_ok_on_reaches_a_running_stage() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: headless, checks: []}
max_parallel: 1
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, depends_on: [endpoint], commit: {message: 'feat: page'}}
",
    );
    w.worker("endpoint", "implement");
    set_wait_for_ok(&mut w, true);
    w.does("endpoint", &[("api/endpoint.txt", "endpoint\n")]);
    let flow = w.approval("endpoint");
    w.c.ok(Work::approve(&flow));
    w.does("page", &[("api/page.txt", "page\n")]);
    let flow = w.approval("page");
    w.c.ok(Work::approve(&flow));
    w.is_done();
}

/// Turning the default off does not approve a stage that already waits for
/// the OK; the stages that have not begun go on without asking.
#[test]
fn turning_wait_for_ok_off_does_not_approve_a_waiting_stage() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: headless, checks: [], on_done: ask}
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, depends_on: [endpoint], commit: {message: 'feat: page'}}
",
    );
    w.does("endpoint", &[("api/endpoint.txt", "endpoint\n")]);
    let flow = w.approval("endpoint");
    set_wait_for_ok(&mut w, false);
    std::thread::sleep(Duration::from_millis(500));
    let id = flow.id.clone();
    let still = w.c.snapshot().flows.into_iter().find(|f| f.id == id).unwrap();
    assert_eq!(still.stage, Stage::Approval, "{still:?}");
    w.c.ok(Work::approve(&flow));
    w.does("page", &[("api/page.txt", "page\n")]);
    w.is_done();
}

/// A stage that sets its own choice keeps it, whatever the plan's default.
#[test]
fn a_stage_with_its_own_choice_keeps_it() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: headless, checks: [], on_done: ask}
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, on_done: auto, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, depends_on: [endpoint], commit: {message: 'feat: page'}}
",
    );
    w.does("endpoint", &[("api/endpoint.txt", "endpoint\n")]);
    w.stage("endpoint", StageStatus::Done);
    w.does("page", &[("api/page.txt", "page\n")]);
    let flow = w.approval("page");
    w.c.ok(Work::approve(&flow));
    w.is_done();
}

#[test]
fn a_shell_beside_a_stage_opens_in_its_first_worktree_and_outlives_it() {
    let mut w = Work::new();
    w.start(
        "name: orders
defaults: {executor: session, checks: []}
finish: [commit]
stages:
  - id: both
    prompt: do both
    folders: [web, api]
    commit: {message: 'feat: both', messages: {web: 'feat: web'}}
",
    );
    let session = w.session("both");
    let shell = w.c.session(Request::StartSession(StartSession {
        place: Place::Folder(session.folder),
        kind: SessionKind::Shell,
        name: None,
        args: vec!["cat".into()],
        size: Size::default(),
        beside: Some(session.id.clone()),
    }));
    assert_eq!((shell.cwd.clone(), shell.plan.clone()), (w.tree("both", "web"), None));
    w.receives(&session, "do both");
    w.change("both", &[("web/new.txt", "new\n")]);
    w.ends_turn(&session, "did both");
    w.is_done();
    // The stage is done a moment before its session ends.
    w.c.wait_session(&session.id, |s| !s.running());
    let shell_now = w.c.snapshot().session(&shell.id).cloned().unwrap();
    assert!(shell_now.running(), "the shell ends with its stage: {shell_now:?}");
}

/// Changes what a stage says about its tests, as the app's stage form does.
fn edit_tests_by(w: &mut Work, stage: &str, by: Option<TestsBy>) -> Plan {
    let plan = w.c.snapshot().plans.into_iter().find(|plan| plan.id == w.plan).unwrap();
    let mut stage = plan.spec.stage(stage).unwrap().clone();
    stage.options.tests_by = by;
    let request = Request::EditStage { origin: w.origin(), plan: w.plan.clone(), stage: Box::new(stage) };
    w.plan_reply(request)
}

/// The plan's default, as the About panel of the app sets it.
fn set_default_tests_by(w: &mut Work, by: TestsBy) -> Plan {
    let plan = w.c.snapshot().plans.into_iter().find(|plan| plan.id == w.plan).unwrap();
    let mut settings = PlanSettings::from(&plan.spec);
    settings.defaults.tests_by = Some(by);
    let request =
        Request::EditPlan { origin: Origin::default(), plan: w.plan.clone(), settings: Box::new(settings) };
    w.plan_reply(request)
}

/// Who writes the tests is changed until a stage starts. A stage that runs
/// keeps what its prompt was given, whatever the plan says afterwards.
#[test]
fn the_tests_choice_is_changed_until_the_stage_starts() {
    let mut w = Work::new();
    let text = "name: orders
defaults: {executor: headless, checks: [tests]}
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, depends_on: [endpoint], commit: {message: 'feat: page'}}
";
    let plan = w.plan_reply(w.submitting(text, false));
    assert_eq!(plan.spec.defaults.tests_by, None);
    let plan = set_default_tests_by(&mut w, TestsBy::Implementer);
    assert_eq!(plan.spec.defaults.tests_by, Some(TestsBy::Implementer));
    let plan = edit_tests_by(&mut w, "page", Some(TestsBy::Check));
    assert_eq!(plan.spec.stage("page").unwrap().options.tests_by, Some(TestsBy::Check));
    // Stages that are not started can change it again, and go back to the plan's.
    let plan = edit_tests_by(&mut w, "page", None);
    assert_eq!(plan.spec.stage("page").unwrap().options.tests_by, None);
    let plan = edit_tests_by(&mut w, "page", Some(TestsBy::Check));
    assert_eq!(plan.spec.stage("page").unwrap().options.tests_by, Some(TestsBy::Check));
    // The rest of the plan stays as it was.
    let page = plan.spec.stage("page").unwrap();
    assert_eq!((page.prompt.as_str(), page.depends_on.len()), ("do the page", 1));
    assert_eq!(plan.spec.stage("endpoint").unwrap().options.tests_by, None);

    w.c.ok(w.start_again());
    let implementer = w.worker("endpoint", "implement");
    assert!(w.brief(&implementer).contains("write the tests of your change"));
    // Its prompt was given: the plan's default changes for the stages that have not started.
    let plan = set_default_tests_by(&mut w, TestsBy::Check);
    assert_eq!(plan.spec.stage("endpoint").unwrap().options.tests_by, Some(TestsBy::Implementer));
    assert_eq!(plan.spec.stage("page").unwrap().options.tests_by, Some(TestsBy::Check));
    assert!(w.brief(&implementer).contains("write the tests of your change"));
    // A stage that is running cannot change.
    let running = plan.spec.stage("endpoint").unwrap().clone();
    let request = Request::EditStage {
        origin: w.origin(),
        plan: w.plan.clone(),
        stage: Box::new(StageSpec { options: StageOptions { tests_by: None, ..running.options }, ..running }),
    };
    assert!(w.c.error(request).contains("running"));
}
