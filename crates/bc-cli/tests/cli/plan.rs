use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use bc_proto::{
    Activity, Agent, AgentChoice, AgentStatus, AgentUpdate, Before, Change, ChangedFile, Check, CheckState,
    CommitInfo, Entry, Event, Executor, FileChange, FinishKind, FinishStep, Flow, Hello, LineCount, Live,
    OnDone, Plan, PlanCheck, PlanRef, PlanRepo, PlanStatus, Question, Reply, RepoChanges, Request, Session,
    Snapshot, Stage, StageKind, StageOptions, StageRepo, StageSpec, StageStatus, Step, StepKind, StepState,
    What, now, send,
};
use serde_json::{Value, json};

use crate::fake::{
    Core, agent, bc, end, plan, run_with_input, run_with_open_pipe, session, snapshot, stage_flow, stderr,
    stdout,
};

/// The usual state with the plan "m9", as `change` leaves it.
fn state(change: impl Fn(&mut Snapshot)) -> Snapshot {
    let mut snapshot = Snapshot { plans: vec![plan("m9", PlanStatus::Running)], ..snapshot() };
    change(&mut snapshot);
    snapshot
}

fn with(change: impl Fn(&mut Snapshot)) -> Core {
    let state = state(change);
    Core::answering(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state.clone())),
        _ => None,
    })
}

/// The requests that do something, without who made them.
fn sent(core: &Core) -> Vec<Value> {
    let mut requests = core.requests();
    requests.retain(|request| request["op"] != "resolve");
    for request in &mut requests {
        request.as_object_mut().unwrap().remove("origin");
    }
    requests
}

fn question(id: i64, agent: Option<&str>, session: Option<&str>) -> Question {
    Question {
        id,
        project: 1,
        session: session.map(Into::into),
        agent: agent.map(Into::into),
        text: format!("Question {id}?\nMore"),
        choices: None,
        asked_at: now(),
    }
}

fn agent_of(id: &str, work: PlanRef) -> Agent {
    Agent { plan: Some(work), session: None, ..agent(id) }
}

fn the_end() -> PlanRef {
    PlanRef { plan: "m9".into(), stage: None }
}

fn commit(id: &str, title: &str) -> CommitInfo {
    CommitInfo { id: id.into(), title: title.into() }
}

#[test]
fn saves_a_plan_and_shows_it() {
    let core = Core::new();
    let output = run_with_input(bc(core.home.path(), &["plan", "new", "m9", "-p", "shop"]), b"name: m9\n");
    let expected = "\
saved the plan.yml of m9
STAGE  WAVE  DEPENDS  FOLDERS  WHO             CHECKS          ON DONE  TITLE
api    1     -        api      session claude  review → tests  auto     The endpoint
web    2     api      web      session claude  review → tests  auto

Wave 1: api
Wave 2: web
At the same time: up to 3
Merge order: api → web
At the end: nothing
";
    assert_eq!(stdout(&output), expected, "{}", stderr(&output));
    let put = json!({"op": "put_plan_file", "plan": "m9", "file": "plan.yml", "text": "name: m9\n"});
    let check = json!({"op": "check_plan", "source": {"saved": "m9"}});
    assert_eq!(sent(&core), [put, check]);
    assert_eq!(core.requests()[0]["origin"]["project"], "shop");

    let file = core.home.path().join("x.yml");
    fs::write(&file, "name: other\n").unwrap();
    core.ok(&["plan", "new", "m9", "--file", file.to_str().unwrap()]);
    assert_eq!(sent(&core)[2]["text"], "name: other\n");
}

#[test]
fn a_wrong_plan_is_saved_anyway() {
    let core = Core::answering(|request| match request {
        Request::CheckPlan { .. } => Some(Reply::Error("stage web depends on nope".into())),
        _ => None,
    });
    let output = run_with_input(bc(core.home.path(), &["plan", "new", "m9"]), b"name: m9");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "saved the plan.yml of m9\n");
    let error = stderr(&output);
    assert!(error.contains("it is saved") && error.ends_with(": stage web depends on nope\n"), "{error}");
    assert_eq!(sent(&core)[0]["op"], "put_plan_file");
    assert_eq!(core.error(&["plan", "validate", "m9"]), "stage web depends on nope");
}

#[test]
fn an_empty_plan_is_not_saved() {
    let core = Core::new();
    for args in [&["plan", "new", "m9"][..], &["plan", "put", "m9", "a.md"]] {
        let output = run_with_open_pipe(bc(core.home.path(), args));
        assert_eq!(output.status.code(), Some(1));
        assert!(stderr(&output).contains("is empty; pass its"), "{}", stderr(&output));
    }
    assert_eq!(sent(&core), [] as [Value; 0]);
}

#[test]
fn saves_and_shows_the_files_of_a_plan() {
    let core = Core::new();
    let output = run_with_input(bc(core.home.path(), &["plan", "put", "m9", "api.md"]), b" Do it.\n");
    assert_eq!(stdout(&output), "saved api.md\n", "{}", stderr(&output));
    for wrong in ["a/b.md", "../b.md", ".b.md", ""] {
        let error = core.error(&["plan", "put", "m9", wrong]);
        assert!(error.contains("can't be the name of a file"), "{error}");
    }
    let put = json!({"op": "put_plan_file", "plan": "m9", "file": "api.md", "text": " Do it.\n"});
    assert_eq!(sent(&core), [put]);
    assert_eq!(core.ok(&["plan", "show", "m9"]), "the text of plan.yml\r\n");
    assert_eq!(core.ok(&["plan", "show", "m9", "api.md"]), "the text of api.md\r\n");
    assert_eq!(core.ok(&["plan", "show", "m9", "-l"]), "api.md\nplan.yml\n");
    assert_eq!(core.ok(&["plan", "path", "m9"]), "/none/plans/m9\n");
}

#[test]
fn a_plan_is_a_name_or_a_file() {
    let core = Core::new();
    let dir = core.home.path().join("work");
    fs::create_dir_all(dir.join("m9")).unwrap();
    let text = "name: x\nstages:\n  - {id: a, prompt_file: a.md}\n  - {id: b, prompt: Do it}\n";
    fs::write(dir.join("plan.yml"), text).unwrap();
    fs::write(dir.join("draft"), text).unwrap();
    fs::write(dir.join("a.md"), "Do a").unwrap();
    let run = |wanted: &str| {
        bc(core.home.path(), &["plan", "validate", wanted]).current_dir(&dir).output().unwrap()
    };
    let absolute = dir.join("plan.yml");
    // A directory with the name is not a plan.
    for wanted in ["m9", "plan.yml", "./plan.yml", "draft", absolute.to_str().unwrap()] {
        assert!(run(wanted).status.success(), "{wanted}: {}", stderr(&run(wanted)));
    }
    let sources: Vec<_> = sent(&core).into_iter().map(|r| r["source"].clone()).collect();
    let file = json!({"text": {"plan": text, "files": {"a.md": "Do a"}}});
    assert_eq!(sources, [json!({"saved": "m9"}), file.clone(), file.clone(), file.clone(), file]);

    let error = |wanted: &str| stderr(&run(wanted));
    assert!(error("nope.yaml").starts_with("bcode: can't read nope.yaml"), "{}", error("nope.yaml"));
    assert!(error("a/m9").starts_with("bcode: can't read a/m9"));
    fs::remove_file(dir.join("a.md")).unwrap();
    assert!(error("plan.yml").contains("a stage has a prompt that is missing: can't read a.md"));
    fs::write(dir.join("plan.yml"), "stages: [").unwrap();
    assert!(
        error("plan.yml").starts_with("bcode: plan.yml: it is not a valid plan"),
        "{}",
        error("plan.yml")
    );
    assert_eq!(sent(&core).len(), 5);
}

#[test]
fn shows_what_the_stages_and_the_defaults_say() {
    let core = Core::answering(|request| {
        let Request::CheckPlan { .. } = request else { return None };
        let choice = |backend: &str, model: &str, effort: Option<&str>| AgentChoice {
            backend: Some(backend.into()),
            model: Some(model.into()),
            effort: effort.map(Into::into),
        };
        let mut spec = plan("m9", PlanStatus::Draft).spec;
        spec.defaults = StageOptions {
            agent: choice("claude", "sonnet", Some("high")),
            checks: Some(vec![]),
            ..Default::default()
        };
        let docs = Step { name: "docs".into(), ..Step::new(StepKind::Custom) };
        spec.stages[1].options = StageOptions {
            executor: Some(Executor::Headless),
            agent: choice("codex", "gpt", None),
            checks: Some(vec![vec![Step::new(StepKind::Review), docs], vec![Step::new(StepKind::Tests)]]),
            on_done: Some(OnDone::Ask),
            ..Default::default()
        };
        let depends_on = vec!["api".into(), "web".into()];
        spec.stages.push(StageSpec {
            id: "all".into(),
            kind: StageKind::Checkpoint,
            depends_on,
            ..Default::default()
        });
        spec.check_agents.review = choice("claude", "opus", None);
        spec.finish = vec![FinishKind::Commit, FinishKind::Merge, FinishKind::Integrate];
        let waves = vec![vec!["api".into()], vec!["web".into()], vec!["all".into()]];
        let order = vec!["api".into(), "web".into(), "all".into()];
        let notices = vec!["web is not a repository".into()];
        Some(Reply::PlanCheck(PlanCheck { spec, waves, order, notices }.into()))
    });
    let expected = "\
STAGE  WAVE  DEPENDS   FOLDERS  WHO                         CHECKS               ON DONE  TITLE
api    1     -         api      session claude/sonnet high  -                    auto     The endpoint
web    2     api       web      headless codex/gpt          review+docs → tests  ask
all    3     api, web  -        checkpoint                  -                    auto

Wave 1: api
Wave 2: web
Wave 3: all
At the same time: up to 3
Merge order: api → web → all
At the end: commit → merge → integrate
Reviews: claude/opus

Take into account:
- web is not a repository
";
    assert_eq!(core.ok(&["plan", "validate", "m9"]), expected);
}

#[test]
fn shows_the_criteria_of_each_stage_before_it_starts() {
    let core = Core::answering(|request| {
        let Request::CheckPlan { .. } = request else { return None };
        let mut spec = plan("m9", PlanStatus::Draft).spec;
        spec.stages[0].criteria = vec!["the list shows the orders".into(), "an empty list says so".into()];
        let waves = vec![vec!["api".into()], vec!["web".into()]];
        let order = vec!["api".into(), "web".into()];
        Some(Reply::PlanCheck(PlanCheck { spec, waves, order, notices: vec![] }.into()))
    });
    let shown = core.ok(&["plan", "validate", "m9"]);
    assert!(
        shown.contains(
            "Criteria: each one has to be met when the stage is done\napi\n  1. the list shows the orders\n  2. an empty list says so\n"
        ),
        "{shown}"
    );
    assert!(!shown.contains("web\n  1."), "{shown}");
}

#[test]
fn the_criteria_of_all_stages_are_one_sheet_that_is_saved_at_once() {
    let core =
        with(|snapshot| snapshot.plans[0].spec.stages[0].criteria = vec!["the list shows the orders".into()]);
    let shown = core.ok(&["plan", "criteria", "m9"]);
    assert!(shown.starts_with("## api\n- the list shows the orders\n## web\n"), "{shown}");
    let state = state(|_| {});
    let saving = Core::answering(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state.clone())),
        Request::SetCriteria { .. } => Some(Reply::Plan(Box::new(plan("m9", PlanStatus::Draft)))),
        _ => None,
    });
    let output = run_with_input(
        bc(saving.home.path(), &["plan", "criteria", "m9", "--set"]),
        b"## api\n- one\n- two\n",
    );
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(saving.requests()[0]["stages"], json!([{"stage": "api", "criteria": ["one", "two"]}]));
    let wrong = run_with_input(bc(saving.home.path(), &["plan", "criteria", "m9", "--set"]), b"- one\n");
    assert!(!wrong.status.success());
    assert!(stderr(&wrong).contains("line 1: a criterion goes under its stage"), "{}", stderr(&wrong));
    assert_eq!(saving.requests().len(), 1, "a sheet that is not right changes nothing");
}

#[test]
fn submits_a_plan() {
    let core = Core::new();
    let told = core.ok(&["plan", "submit", "m9"]);
    assert_eq!(told, "submitted m9-2; the user starts it in the app or with `bcode plan start m9-2`\n");
    let told = core.ok(&["plan", "submit", "m9", "--start"]);
    assert_eq!(told, "started m9-2; follow it with `bcode plan status m9-2`\n");
    let submit = |start| json!({"op": "submit_plan", "source": {"saved": "m9"}, "start": start});
    assert_eq!(sent(&core), [submit(false), submit(true)]);
}

#[test]
fn lists_plans() {
    let core = with(|snapshot| {
        let done = Plan { status: PlanStatus::Done, ..plan("old", PlanStatus::Done) };
        snapshot.plans.insert(0, done);
        snapshot.plans.push(plan("next", PlanStatus::Draft));
        snapshot.plans.push(Plan { project: 2, ..plan("other", PlanStatus::Draft) });
        snapshot.plans[1].stages[0].status = StageStatus::Done;
        snapshot.plans[1].stages[1].status = StageStatus::Running;
        snapshot.flows = vec![stage_flow("web", Stage::Approval)];
    });
    let expected = "\
PLAN  STATUS       STAGES  WAITS FOR            AGE  TITLE
old   done         0/2                          3m   Public API
m9    running      1/2     your approval (web)  3m   Public API
next  not started  0/2     its start            3m   Public API
";
    assert_eq!(core.ok(&["plan", "ls"]), expected);
    let json: Value = serde_json::from_str(&core.ok(&["plan", "ls", "--json"])).unwrap();
    assert_eq!((json.as_array().unwrap().len(), &json[1]["id"]), (3, &json!("m9")));
    assert_eq!(Core::new().ok(&["plan", "ls"]), "no plans\n");
}

#[test]
fn shows_how_a_plan_goes() {
    let core = with(|snapshot| {
        let plan = &mut snapshot.plans[0];
        plan.spec.description = "For partners".into();
        let repo = |name: &str, declared, commits| StageRepo {
            root: format!("/none/{name}").into(),
            name: name.into(),
            worktree: format!("/none/w/{name}").into(),
            declared,
            start: None,
            since: None,
            tip: None,
            commits,
        };
        let api = &mut plan.stages[0];
        api.status = StageStatus::Done;
        api.repos = vec![repo("api", true, vec![commit("1a2b3c4d5e", "feat: x")]), repo("web", true, vec![])];
        api.warnings = vec!["api has no tests".into()];
        let web = &mut plan.stages[1];
        web.status = StageStatus::Running;
        web.agent = Some("a1b2".into());
        web.repos = vec![repo("web", true, vec![]), repo("api", false, vec![])];
        let check = |name: &str, state| Check {
            name: name.into(),
            group: 0,
            agent: None,
            state,
            summary: None,
            findings: vec![],
            unread: vec![],
            denied: vec![],
        };
        let checks = vec![check("review", CheckState::Running), check("tests", CheckState::Pending)];
        snapshot.flows = vec![Flow { checks, ..stage_flow("web", Stage::Checking) }];
    });
    let expected = "\
m9 (Public API): running, 1/2 stages done, 3m
About: For partners

api (The endpoint): done
  Branch: wip/m9-api
  api: 1a2b3c4 feat: x
  web: no commits
  Warning: api has no tests

web: checking (review), round 0/2
  Branch: wip/m9-web
  web: no commits
  Agent: a1b2, see it with `bcode plan logs m9 web`
";
    assert_eq!(core.ok(&["plan", "status", "m"]), expected);
    let json: Value = serde_json::from_str(&core.ok(&["plan", "status", "m9", "--json"])).unwrap();
    assert_eq!(json["stages"][1]["status"], "running");
    assert!(core.error(&["plan", "status", "x"]).starts_with("there is no plan \"x\""));
}

#[test]
fn says_what_each_stage_waits_for() {
    let status = |change: &dyn Fn(&mut Snapshot)| with(change).ok(&["plan", "status", "m9"]);
    let api = || PlanRef::stage("m9", "api");
    let approval = status(&|s| {
        s.flows = vec![Flow { reason: Some("a risk".into()), ..stage_flow("api", Stage::Approval) }];
    });
    assert!(approval.contains("\nWaits for: your approval (api)\n"), "{approval}");
    assert!(approval.contains("api (The endpoint): waits for your approval, round 0/2\n  Why: a risk\n"));
    assert!(approval.contains("`bcode plan approve m9 api` or `bcode plan reject m9 api <feedback>`"));

    let stopped = status(&|s| s.flows = vec![stage_flow("api", Stage::Stopped)]);
    assert!(
        stopped.contains("  Next: `bcode workflow check m9/api`, `bcode workflow skip m9/api`"),
        "{stopped}"
    );

    let asked = status(&|s| {
        s.agents.push(agent_of("e5f6", api()));
        s.questions.push(question(20, Some("e5f6"), None));
    });
    assert!(asked.contains("api (The endpoint): waits for an answer\n  Question q20: Question 20? [+]\n"));
    assert!(asked.contains("  Next: `bcode plan answer m9 api <answer>`"), "{asked}");

    let permission = status(&|s| {
        let live = Live { state: Activity::Permission, ..Live::default() };
        s.sessions.push(Session { plan: Some(api()), live, ..session("s1") });
    });
    assert!(permission.contains("Waits for: a permission (api)"), "{permission}");

    let waiting = |stage| {
        status(&|s| {
            let live = Live { state: Activity::Waiting, ..Live::default() };
            s.sessions.push(Session { plan: Some(api()), live, ..session("s1") });
            s.flows = vec![stage_flow("api", stage)];
        })
    };
    let turn = waiting(Stage::Working);
    assert!(turn.contains("Waits for: you in a session (api)"), "{turn}");
    let checked = waiting(Stage::Checking);
    assert!(!checked.contains("Waits for"), "{checked}");

    let failed = status(&|s| {
        let stage = &mut s.plans[0].stages[0];
        (stage.status, stage.error) = (StageStatus::Failed, Some("no\nluck".into()));
        s.plans[0].stages[1].status = StageStatus::Blocked;
    });
    assert!(failed.contains("  Error: no\n         luck\n  Next: `bcode plan retry m9 api`\n"), "{failed}");
    assert!(failed.contains("\nweb: blocked by one that failed\n"), "{failed}");

    let why = |reason: &str| {
        status(&|s| {
            let stage = &mut s.plans[0].stages[0];
            (stage.status, stage.error) = (StageStatus::Failed, Some("no luck".into()));
            s.flows = vec![Flow { reason: Some(reason.into()), ..stage_flow("api", Stage::Stopped) }];
        })
    };
    let same = why("no luck");
    assert!(same.contains("  Error: no luck\n") && !same.contains("Why:"), "it is told once: {same}");
    let other = why("a check failed");
    assert!(other.contains("  Why: a check failed\n") && other.contains("  Error: no luck\n"), "{other}");

    let draft = status(&|s| s.plans[0].status = PlanStatus::Draft);
    assert!(draft.contains("\nNext: `bcode plan start m9`\n"), "{draft}");
}

#[test]
fn shows_the_end_in_each_repository() {
    let core = with(|snapshot| {
        let plan = &mut snapshot.plans[0];
        plan.status = PlanStatus::Closing;
        plan.stages.iter_mut().for_each(|stage| stage.status = StageStatus::Done);
        let step = |kind, state, detail: Option<&str>| FinishStep {
            kind,
            state,
            detail: detail.map(Into::into),
            agent: None,
            failed_at: None,
        };
        plan.finish = vec![
            step(FinishKind::Merge, StepState::Done, Some("2 stages")),
            step(FinishKind::Integrate, StepState::Failed, Some("web has changes in the way")),
            step(FinishKind::Pr, StepState::Pending, None),
        ];
        let repo = |name: &str| PlanRepo {
            root: format!("/none/{name}").into(),
            name: name.into(),
            base: None,
            target: Some("feat/public-api".into()),
            pr_base: None,
            from: None,
            worktree: None,
            result: None,
            commits: vec![commit("1a2b3c4d5e", "feat: x")],
            integrated: false,
            pushed: false,
            pr: None,
            problem: None,
        };
        let pr = Some("https://example.com/1".into());
        plan.repos = vec![
            PlanRepo { integrated: true, pushed: true, pr, ..repo("api") },
            PlanRepo { problem: Some("a.rs has changes".into()), ..repo("web") },
        ];
    });
    let text = core.ok(&["plan", "status", "m9"]);
    let expected = "
At the end:
  done     merge: 2 stages
  failed   integrate: web has changes in the way
  pending  pr
  Next: correct what is wrong, and `bcode plan retry m9`

api on feat/public-api: integrated, pushed
  PR: https://example.com/1
  1a2b3c4 feat: x

web on feat/public-api: not integrated
  Problem: a.rs has changes
  1a2b3c4 feat: x
";
    assert!(text.ends_with(expected), "{text}");
    assert!(text.contains("Waits for: a retry (integrate)\n"), "{text}");
}

fn text(text: &str) -> AgentUpdate {
    AgentUpdate::Entries(vec![Entry { at: 1, what: What::Text { text: text.into() } }])
}

/// A core whose agents say their id and end.
fn talking(answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) -> Core {
    Core::with(Hello::new(), answer, |request, mut stream| {
        if let Request::WatchAgent { agent: id } = request {
            let _ = send(&mut stream, &text(&format!("I am {id}")));
            end(&mut stream, Agent { status: AgentStatus::Done, ..agent(id) }, None);
        }
    })
}

const FIRST: &str = "── review a1b2, claude/opus, done ──\nI am a1b2\n";
const SECOND: &str = "── review e5f6, claude/opus, done ──\nI am e5f6\n";

fn done(id: &str, work: PlanRef) -> Agent {
    Agent { status: AgentStatus::Done, ..agent_of(id, work) }
}

#[test]
fn prints_what_the_agents_of_a_stage_did() {
    let api = || PlanRef::stage("m9", "api");
    let core = talking(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state(|s| {
            s.plans[0].stages[0].session = Some("k3f9".into());
        }))),
        Request::PlanAgents { stage: Some(stage), .. } if stage == "api" => {
            Some(Reply::Agents(vec![done("a1b2", api()), done("e5f6", api())]))
        }
        Request::PlanAgents { stage: None, .. } => {
            Some(Reply::Agents(vec![done("a1b2", api()), done("e5f6", the_end())]))
        }
        _ => None,
    });
    let session = "Session k3f9 does m9/api: open it with `bcode attach k3f9`\n";
    assert_eq!(core.ok(&["plan", "logs", "m9", "api"]), format!("{session}{FIRST}{SECOND}"));
    assert_eq!(core.ok(&["plan", "logs", "m9", "end"]), SECOND, "only the ones of the end");
    assert_eq!(core.ok(&["plan", "logs", "m9", "web"]), "no agent has worked on m9/web yet\n");
    assert!(core.error(&["plan", "logs", "m9", "x"]).ends_with("its stages are api, web"));
}

#[test]
fn follows_the_agents_that_start_later() {
    let later = Arc::new(AtomicBool::new(false));
    let seen = later.clone();
    let core = talking(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state(|s| {
            if seen.load(Ordering::Relaxed) {
                s.plans[0].stages[0].status = StageStatus::Done;
            }
        }))),
        Request::PlanAgents { .. } => {
            let work = || PlanRef::stage("m9", "api");
            let mut agents = vec![done("a1b2", work())];
            // From the second time on.
            if seen.swap(true, Ordering::Relaxed) {
                agents.push(done("e5f6", work()));
            }
            Some(Reply::Agents(agents))
        }
        _ => None,
    });
    assert_eq!(core.ok(&["plan", "logs", "m9", "api", "-f"]), format!("{FIRST}{SECOND}"));
    assert!(later.load(Ordering::Relaxed));
}

fn changes(name: &str) -> RepoChanges {
    let lines = Some(LineCount { added: 8, removed: 2 });
    let file = |path: &str| ChangedFile {
        path: path.into(),
        change: FileChange::Modified,
        lines,
        before: Before::No,
    };
    RepoChanges {
        root: format!("/none/{name}").into(),
        name: name.into(),
        branch: Some("wip/m9-api".into()),
        message: format!("fix: {name}"),
        files: vec![file("a.rs")],
        more_files: 0,
        made: vec![],
        traces: vec![],
        commit: None,
    }
}

fn approval() -> Flow {
    Flow { repos: vec![changes("api"), changes("web")], ..stage_flow("api", Stage::Approval) }
}

/// A core where the stage "api" waits for approval, and then is over.
fn approving(finish: Vec<FinishKind>) -> Core {
    let approved = Arc::new(AtomicBool::new(false));
    let seen = approved.clone();
    let state = state(|s| {
        s.flows = vec![approval()];
        s.plans[0].spec.finish = finish.clone();
        // It says nothing about plans.
        s.projects[0].config.commit = false;
    });
    let answer = move |request: &Request| match request {
        Request::Snapshot | Request::Subscribe => Some(Reply::Snapshot(state.clone())),
        Request::Approve { .. } => {
            approved.store(true, Ordering::Relaxed);
            Some(Reply::Ok)
        }
        _ => None,
    };
    Core::with(Hello::new(), answer, move |request, mut stream| {
        if !matches!(request, Request::Subscribe) {
            return;
        }
        while !seen.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(5));
        }
        let mut made = Flow { stage: Stage::Committing, revision: 6, ..approval() };
        made.repos.iter_mut().for_each(|repo| repo.commit = Some("1a2b3c4d5e6f".into()));
        let changes = [Change::Flow(made.into()), Change::FlowClosed("m9/api".into())];
        for (change, seq) in changes.into_iter().zip(2..) {
            let _ = send(&mut stream, &Event { seq, change });
        }
    })
}

#[test]
fn approves_a_stage() {
    let core = approving(vec![FinishKind::Commit]);
    let out = core.ok(&["plan", "approve", "m9", "api", "--yes", "-m", "feat: mine"]);
    assert!(out.starts_with("api on wip/m9-api: 1 file\n"), "{out}");
    assert!(out.ends_with("\napi: 1a2b3c4 feat: mine\nweb: 1a2b3c4 feat: mine\n"), "{out}");
    let commit =
        |name: &str| json!({"root": format!("/none/{name}"), "message": "feat: mine", "leave_out": []});
    let commits = [commit("api"), commit("web")];
    let expected = json!({"op": "approve", "flow": "m9/api", "revision": 5, "commits": commits});
    assert_eq!(sent(&core), [expected]);
}

#[test]
fn a_plan_may_not_commit() {
    let core = approving(vec![]);
    let error = core.error(&["plan", "approve", "m9", "api", "--yes", "-m", "x"]);
    assert_eq!(error, "the plan does not commit");
    core.ok(&["plan", "approve", "m9", "api", "--yes"]);
    assert_eq!(sent(&core)[0]["commits"], json!([]));
}

#[test]
fn rejects_a_stage() {
    let core = with(|s| s.flows = vec![approval()]);
    assert_eq!(core.ok(&["plan", "reject", "m9", "api", "use", "a", "map"]), "sent back to m9/api\n");
    core.ok(&["plan", "reject", "m9", "api"]);
    let output = run_with_input(bc(core.home.path(), &["plan", "reject", "m9", "api", "-"]), b"one\ntwo\n");
    assert!(output.status.success(), "{}", stderr(&output));
    let reject = |text| json!({"op": "reject", "flow": "m9/api", "revision": 5, "feedback": text});
    assert_eq!(sent(&core), [reject("use a map"), reject(""), reject("one\ntwo")]);
}

#[test]
fn only_what_waits_for_approval_is_decided() {
    let core = with(|s| s.flows = vec![stage_flow("api", Stage::Working)]);
    let error = core.error(&["plan", "approve", "m9", "api", "--yes"]);
    assert_eq!(error, "m9/api does not wait for approval: working");
    let error = core.error(&["plan", "reject", "m9", "web"]);
    assert_eq!(error, "m9/web does not wait for approval: pending, after api");
    assert_eq!(sent(&core), [] as [Value; 0]);
}

#[test]
fn answers_the_question_of_a_stage() {
    let core = with(|s| {
        let api = || PlanRef::stage("m9", "api");
        s.sessions.push(Session { plan: Some(api()), ..session("s1") });
        s.agents = vec![agent_of("e5f6", the_end()), Agent { session: Some("s2".into()), ..agent("a1b2") }];
        s.sessions.push(Session { plan: Some(PlanRef::stage("m9", "web")), ..session("s2") });
        // Of the session of a stage, of the end, and of two of another stage.
        s.questions.push(question(20, None, Some("s1")));
        s.questions.push(question(21, Some("e5f6"), None));
        s.questions.push(question(22, Some("a1b2"), Some("s2")));
        s.questions.push(question(23, None, Some("s2")));
    });
    core.ok(&["plan", "answer", "m9", "api", "use", "a", "map"]);
    core.ok(&["plan", "answer", "m9", "end", "2"]);
    let answers: Vec<_> =
        sent(&core).iter().map(|r| (r["question"].clone(), r["answer"]["text"].clone())).collect();
    assert_eq!(answers, [(json!(20), json!("use a map")), (json!(21), json!("2"))]);
    let error = core.error(&["plan", "answer", "m9", "web", "x"]);
    let expected = "\
which question? Answer it with `bcode answer <question> <answer>`:
  q22 Question 22? [+]
  q23 Question 23? [+]";
    assert_eq!(error, expected);
    let quiet = with(|_| {});
    let error = quiet.error(&["plan", "answer", "m9", "end", "x"]);
    assert_eq!(error, "no question of the end of m9 waits for an answer; see `bcode questions`");
}

#[test]
fn controls_plans_and_stages() {
    let core = with(|_| {});
    let told = core.ok(&["plan", "start", "m9"]);
    assert_eq!(told, "started m9; follow it with `bcode plan status m9`\n");
    assert_eq!(core.ok(&["plan", "retry", "m9"]), "trying m9 again\n");
    assert_eq!(core.ok(&["plan", "retry", "m", "api"]), "trying m9/api again\n");
    assert!(core.ok(&["plan", "cancel", "m9"]).ends_with("Go on with `bcode plan start m9`\n"));
    assert!(core.ok(&["plan", "cancel", "m9", "api"]).ends_with("Go on with `bcode plan retry m9 api`\n"));
    core.ok(&["plan", "switch", "m9", "api", "--executor", "headless", "--backend", "codex"]);
    core.ok(&["plan", "switch", "m9", "api", "--model", "opus", "--effort", "high"]);
    let request = |op: &str, stage: Option<&str>| json!({"op": op, "plan": "m9", "stage": stage});
    let switch = |executor: Option<&str>, agent: Value| json!({"op": "switch_stage", "plan": "m9", "stage": "api", "to": {"executor": executor, "agent": agent}});
    let expected = [
        json!({"op": "start_plan", "plan": "m9"}),
        request("retry_plan", None),
        request("retry_plan", Some("api")),
        request("cancel_plan", None),
        request("cancel_plan", Some("api")),
        switch(Some("headless"), json!({"backend": "codex", "model": null, "effort": null})),
        switch(None, json!({"backend": null, "model": "opus", "effort": "high"})),
    ];
    assert_eq!(sent(&core), expected);
    for args in [&["retry", "m9", "x"][..], &["cancel", "m9", "x"], &["switch", "m9", "x", "--model", "y"]] {
        let error = core.error(&[&["plan"], args].concat());
        assert_eq!(error, "m9 has no stage \"x\"; its stages are api, web");
    }
    assert_eq!(sent(&core).len(), expected.len());
}

#[test]
fn says_what_cleaning_kept_and_lost() {
    let core = with(|_| {});
    let kept = "\
Kept, because it is nowhere else:
  api: wip/m9-api at 1a2b3c4, with commits that no other branch has
";
    let lost = "\
Removed, although it was nowhere else:
  api: wip/m9-api; get it back with `git branch wip/m9-api 1a2b3c4d5e6f`
";
    let more = "`bcode plan clean m9 --force` removes it too.\n";
    assert_eq!(core.ok(&["plan", "clean", "m9"]), format!("cleaned m9\n{kept}{more}"));
    assert_eq!(core.ok(&["plan", "clean", "m9", "--force"]), format!("cleaned m9\n{lost}"));
    assert_eq!(core.ok(&["plan", "rm", "m9"]), format!("forgot m9\n{kept}"));
    assert_eq!(core.ok(&["plan", "rm", "m9", "--force"]), format!("forgot m9\n{lost}"));
    let request = |op: &str, force| json!({"op": op, "plan": "m9", "force": force});
    let expected = [
        request("clean_plan", false),
        request("clean_plan", true),
        request("remove_plan", false),
        request("remove_plan", true),
    ];
    assert_eq!(sent(&core), expected);
}

#[test]
fn errors_of_the_core_are_told() {
    let state = state(|_| {});
    let core = Core::answering(move |request| match request {
        Request::Snapshot => Some(Reply::Snapshot(state.clone())),
        Request::CleanPlan { .. } => Some(Reply::Error("m9 is running; cancel it first".into())),
        _ => None,
    });
    assert_eq!(core.error(&["plan", "clean", "m9"]), "m9 is running; cancel it first");
}

#[test]
fn workflow_does_not_choose_the_stage_of_a_plan() {
    let core = with(|s| s.flows = vec![approval(), stage_flow("web", Stage::Stopped)]);
    let error = core.error(&["wf", "approve", "--yes"]);
    assert_eq!(error, "only stages of plans wait for approval; say which one: m9/api");
    assert!(core.error(&["wf", "reject", "use a map"]).starts_with("only stages of plans"));
    assert!(core.error(&["wf", "check"]).ends_with("say which one: m9/web"));
    assert!(core.error(&["wf", "stop"]).ends_with("say which one: m9/api, m9/web"));
    assert_eq!(sent(&core), [] as [Value; 0]);
    let all = core.ok(&["wf", "status"]);
    assert!(all.starts_with("m9/api: waiting for approval") && all.contains("\nm9/web: stopped"), "{all}");

    // With its name, it is what the user wants.
    assert_eq!(core.ok(&["wf", "check", "m9/web"]), "checking m9/web\n");
    core.ok(&["wf", "reject", "m9/api", "use a map"]);
    assert!(core.ok(&["wf", "diff", "m9/api", "--repo", "web"]).contains("/none/web"));
    let error = core.error(&["wf", "stop", "m9/api"]);
    assert_eq!(error, "m9/api is a stage of a plan; stop it with `bcode plan cancel m9 api`");
    let flows: Vec<_> = sent(&core).into_iter().map(|r| r["flow"].clone()).collect();
    assert_eq!(flows, ["m9/web", "m9/api", "m9/api"]);
}

#[test]
fn workflow_goes_on_with_the_other_sessions() {
    let core = with(|s| {
        let work = PlanRef::stage("m9", "api");
        s.sessions.push(Session { plan: Some(work.clone()), ..session("s1") });
        let own = Flow { session: Some("s1".into()), ..approval() };
        let usual = Flow { id: "k3f9".into(), session: Some("k3f9".into()), plan: None, ..approval() };
        s.flows = vec![own, usual];
    });
    core.ok(&["wf", "reject", "use a map"]);
    core.ok(&["wf", "start"]);
    assert_eq!((&sent(&core)[0]["flow"], &sent(&core)[1]["session"]), (&json!("k3f9"), &json!("k3f9")));
    // The session of a stage leads to it.
    assert!(core.ok(&["wf", "status", "s1"]).starts_with("m9/api: waiting for approval"));
}
