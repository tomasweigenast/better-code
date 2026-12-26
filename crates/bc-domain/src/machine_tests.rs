//! The cases of workflow_test.go and steps_test.go, one by
//! one, and the ones that are new here. The ones about the engine, with
//! sessions and agents, are in bc-core.

use bc_proto::{ChangedFile, FileChange, PlanRef, StepKind, Trace, TracePlace};

use super::*;

fn config() -> ProjectConfig {
    ProjectConfig::default()
}

fn only(kind: StepKind) -> ProjectConfig {
    ProjectConfig { checks: vec![vec![Step::new(kind)]], ..config() }
}

fn begin(task: &str) -> Machine {
    let (mut machine, actions) = Machine::start("s1".into(), 1, task.into());
    assert_eq!(actions, [Action::Send(Message::Task(task.into()))]);
    assert_eq!(machine.prompted(task), []);
    machine
}

/// The session says that it finished, and ends its turn.
fn finish(machine: &mut Machine, summary: &str, config: &ProjectConfig) -> Vec<Action> {
    machine.ready(summary, None).unwrap();
    machine.turn_ended(true, config)
}

fn note(kind: NoteKind, title: &str) -> Note {
    Note {
        id: 1,
        project: 1,
        session: None,
        agent: None,
        author: "review".into(),
        kind,
        title: title.into(),
        body: String::new(),
        at: 0,
    }
}

fn ok() -> Outcome {
    judge(&AgentStatus::Done, vec![note(NoteKind::ResultOk, "fine")]).unwrap()
}

fn found(kind: NoteKind, title: &str) -> Outcome {
    let verdict = if kind == NoteKind::Risk { NoteKind::ResultFail } else { NoteKind::ResultOk };
    judge(&AgentStatus::Done, vec![note(kind, title), note(verdict, "looked at it")]).unwrap()
}

fn repo(files: &[(&str, Before)]) -> RepoChanges {
    let file = |&(path, before): &(&str, Before)| ChangedFile {
        path: path.into(),
        change: FileChange::Modified,
        lines: None,
        before,
    };
    RepoChanges {
        root: "/w/api".into(),
        name: "api".into(),
        branch: Some("main".into()),
        message: "fix: it".into(),
        files: files.iter().map(file).collect(),
        more_files: 0,
        made: vec![],
        traces: vec![],
        commit: None,
    }
}

fn changes() -> Vec<RepoChanges> {
    vec![repo(&[("a.rs", Before::No)])]
}

fn stage(machine: &Machine) -> Stage {
    machine.flow().stage
}

fn revision(machine: &Machine) -> u64 {
    machine.flow().revision
}

fn reason(machine: &Machine) -> &str {
    machine.flow().reason.as_deref().unwrap_or_default()
}

/// The steps that an action runs.
fn runs(actions: &[Action]) -> Vec<&str> {
    let steps = actions.iter().filter_map(|a| if let Action::Check(steps) = a { Some(steps) } else { None });
    steps.flatten().map(|step| step.name.as_str()).collect()
}

const DRAFT: Action = Action::Draft { messages: true };

/// they are notes now, and nothing reads a text.
#[test]
fn findings_are_the_notes_of_an_agent() {
    let judge = |status, notes| judge(&status, notes).unwrap();
    let notes = vec![
        note(NoteKind::Risk, "a.go:3 bug"),
        note(NoteKind::Nit, "x"),
        note(NoteKind::Info, "RISK is only a word here"),
        note(NoteKind::ResultOk, "all fine"),
    ];
    let outcome = judge(AgentStatus::Done, notes);
    assert_eq!((outcome.state, outcome.findings.len()), (CheckState::Failed, 3), "a risk is never fine");
    assert_eq!(outcome.summary.as_deref(), Some("all fine"));

    assert_eq!(ok().state, CheckState::Passed);
    let failed = judge(AgentStatus::Done, vec![note(NoteKind::ResultFail, "2 tests fail")]);
    assert_eq!((failed.state, failed.summary.as_deref()), (CheckState::Failed, Some("2 tests fail")));
    let changed_its_mind = vec![note(NoteKind::ResultFail, "no"), note(NoteKind::ResultOk, "yes")];
    assert_eq!(judge(AgentStatus::Done, changed_its_mind).state, CheckState::Passed);

    let silent = judge(AgentStatus::Done, vec![note(NoteKind::Nit, "x")]);
    assert_eq!(silent.state, CheckState::Error, "saying nothing is not an approval");
    let broken = judge(AgentStatus::Failed { error: "boom".into() }, vec![]);
    assert_eq!((broken.state, broken.summary.as_deref()), (CheckState::Error, Some("boom")));
    assert_eq!(judge(AgentStatus::Stopped, vec![]).state, CheckState::Error);
    assert_eq!(super::judge(&AgentStatus::Interrupted, vec![]), None);
}

#[test]
fn asks_before_it_commits() {
    let config = config();
    let mut m = begin("do X");
    let actions = finish(&mut m, "done", &config);
    assert_eq!((stage(&m), runs(&actions)), (Stage::Checking, vec!["review"]));
    assert_eq!(actions.last(), Some(&Action::Compact));
    let actions = m.checked("review", false, ok(), &config);
    assert_eq!((stage(&m), runs(&actions)), (Stage::Checking, vec!["tests"]));
    assert_eq!(actions.len(), 1, "it is compacted once");
    assert_eq!(m.checked("tests", true, ok(), &config), [DRAFT]);
    assert_eq!(m.drafted(changes(), None, &config), []);
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, ""));
    let commits = m.proposed();
    let actions = m.approve(revision(&m), commits.clone(), &config).unwrap();
    assert_eq!((stage(&m), actions), (Stage::Committing, vec![Action::Commit(commits)]));
    assert_eq!((m.committed(&config), stage(&m)), (vec![Action::Clear], Stage::Clearing));
    assert_eq!(m.cleared(&config), [Action::Next]);
}

/// Automatic approval happens only when no risk is left.
#[test]
fn approves_by_itself_only_without_risks() {
    let config = ProjectConfig { auto_approve: true, max_rounds: 1, ..only(StepKind::Review) };
    let mut m = begin("p");
    finish(&mut m, "ok", &config);
    assert_eq!(m.checked("review", false, found(NoteKind::Nit, "a.go:1 ugly"), &config), [DRAFT]);
    let actions = m.drafted(changes(), None, &config);
    assert!(matches!(actions[..], [Action::Commit(_)]), "{actions:?}");
    assert_eq!(stage(&m), Stage::Committing);

    let mut m = begin("p");
    finish(&mut m, "ok", &config);
    let actions = m.checked("review", false, found(NoteKind::Risk, "a.go:1 bug"), &config);
    let [Action::Send(Message::Fix { checks, findings })] = &actions[..] else { panic!("{actions:?}") };
    assert_eq!(checks, &["review"]);
    assert!(findings.starts_with("## review\nlooked at it\n- RISK R"), "{findings}");
    assert!(findings.ends_with(" a.go:1 bug"), "{findings}");
    assert_eq!((stage(&m), m.flow().round), (Stage::Fixing, 1));
    m.prompted("the correction");
    finish(&mut m, "fixed", &config);
    assert_eq!(m.checked("review", false, found(NoteKind::Risk, "a.go:1 still"), &config), [DRAFT]);
    assert_eq!(m.drafted(changes(), None, &config), [], "a risk that survives is never approved");
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, UNRESOLVED));
    let actions = m.reject(revision(&m), " do it differently ").unwrap();
    assert_eq!(actions, [Action::Send(Message::Reject("do it differently".into()))]);
    assert_eq!((stage(&m), m.flow().round), (Stage::Fixing, 0));
}

#[test]
fn ignores_what_is_out_of_place() {
    let config = config();
    let mut m = begin("p");
    let before = m.clone();
    assert!(m.approve(revision(&m), vec![], &config).is_err());
    assert!(m.reject(revision(&m), "").is_err());
    assert!(m.decide_checks(revision(&m), true, &config).is_err());
    assert_eq!((m.cleared(&config), m.committed(&config)), (vec![], vec![]));
    assert_eq!(m.checked("review", false, ok(), &config), []);
    assert_eq!(m.drafted(changes(), None, &config), []);
    assert_eq!(m, before);

    finish(&mut m, "x", &config);
    assert_eq!(m.checked("tests", true, ok(), &config), [], "not its turn yet");
    assert!(m.ready("again", None).is_err());
    assert_eq!(m.turn_ended(true, &config), []);
    assert_eq!(stage(&m), Stage::Checking);
    let broken = judge(&AgentStatus::Failed { error: "boom".into() }, vec![]).unwrap();
    assert_eq!(m.checked("review", false, broken, &config), [DRAFT], "the tests are not worth running");
    assert_eq!(m.checked("review", false, ok(), &config), [], "it already answered");
    m.drafted(changes(), None, &ProjectConfig { auto_approve: true, ..config });
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, "A check could not run. review: boom"));
}

#[test]
fn a_group_is_judged_when_all_of_it_answered() {
    let perf = Step { name: "perf".into(), prompt: "check perf".into(), ..Step::new(StepKind::Custom) };
    let config = ProjectConfig {
        checks: vec![vec![Step::new(StepKind::Review), perf], vec![Step::new(StepKind::Tests)]],
        auto_approve: true,
        commit: false,
        clear: false,
        next: false,
        ..config()
    };
    let mut m = begin("do it");
    let actions = finish(&mut m, "done", &config);
    assert_eq!(runs(&actions), ["review", "perf"]);
    assert_eq!(
        m.checked("perf", false, found(NoteKind::Risk, "slow loop"), &config),
        [],
        "review still works"
    );
    let actions = m.checked("review", false, found(NoteKind::Info, "fine"), &config);
    let [Action::Send(Message::Fix { checks, findings })] = &actions[..] else { panic!("{actions:?}") };
    assert_eq!((stage(&m), checks.as_slice()), (Stage::Fixing, ["perf".to_owned()].as_slice()));
    assert!(findings.contains("slow loop") && !findings.contains("fine"), "{findings}");
    // After the correction it starts from the first group.
    m.prompted("fix");
    assert_eq!(runs(&finish(&mut m, "fixed", &config)), ["review", "perf"]);
    m.checked("review", false, ok(), &config);
    assert_eq!(runs(&m.checked("perf", false, ok(), &config)), ["tests"]);
    assert_eq!(m.checked("tests", true, ok(), &config), [Action::Draft { messages: false }]);
    assert_eq!(m.drafted(changes(), None, &config), [Action::Done]);
}

/// The machine's part : a turn can end in the middle
/// the work.
#[test]
fn waits_for_the_session_to_say_that_it_finished() {
    let config = config();
    let mut m = begin("p");
    assert_eq!(m.turn_ended(true, &config), []);
    assert_eq!((stage(&m), reason(&m)), (Stage::Stopped, ""));
    assert!(m.approve(revision(&m), vec![], &config).is_err(), "it is not finished");
    let stopped = revision(&m);
    m.turn_ended(true, &config);
    assert_eq!(revision(&m), stopped, "it already ended");
    m.prompted("go on");
    assert_eq!((stage(&m), m.request().as_str()), (Stage::Working, "p"));
    assert!(m.decide_checks(stopped, true, &config).is_err(), "it was about the other turn");
    assert_eq!(runs(&finish(&mut m, "done", &config)), ["review"]);

    // The user can also say it for the session.
    let mut m = begin("p");
    m.turn_ended(true, &config);
    assert_eq!(runs(&m.decide_checks(revision(&m), true, &config).unwrap()), ["review"]);
}

/// A check that ended without its verdict.
fn broken() -> Outcome {
    judge(&AgentStatus::Done, vec![]).unwrap()
}

#[test]
fn a_check_that_could_not_run_runs_again_and_the_others_stay() {
    let checks = vec![vec![Step::new(StepKind::Review), Step::new(StepKind::Tests)]];
    let config = ProjectConfig { checks, auto_approve: true, ..config() };
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, found(NoteKind::Risk, "a.go:1 bug"), &config);
    m.prompted("fix it");
    assert_eq!(runs(&finish(&mut m, "fixed", &config)), ["review", "tests"]);
    m.checked("review", false, found(NoteKind::Nit, "a.go:2 ugly"), &config);
    assert!(m.is_reviewed());
    m.checked("tests", true, broken(), &config);
    m.drafted(changes(), None, &config);
    assert!(m.flow().can_check_again());
    let round = m.flow().round;

    let seen = revision(&m);
    assert_eq!(runs(&m.check_again(seen, false, &config).unwrap()), ["tests"]);
    assert_eq!((stage(&m), m.flow().round), (Stage::Checking, round));
    assert_eq!(m.flow().checks[0].state, CheckState::Passed);
    assert_eq!(m.flow().checks[0].findings.len(), 1, "what the review found is still there");
    assert!(m.check_again(seen, false, &config).is_err(), "it was already decided");
    // A core that stops now runs only that one too.
    assert_eq!(runs(&m.clone().resume(vec![], &config)), ["tests"]);
    assert_eq!(m.checked("tests", true, ok(), &config), [DRAFT]);
    let actions = m.drafted(changes(), None, &config);
    assert!(matches!(actions[..], [Action::Commit(_)]), "nothing is left to ask: {actions:?}");
}

#[test]
fn the_checks_that_were_waiting_go_after_the_one_that_runs_again() {
    let config = config();
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, broken(), &config);
    m.drafted(changes(), None, &config);
    assert_eq!(runs(&m.check_again(revision(&m), false, &config).unwrap()), ["review"]);
    assert!(!m.is_reviewed());
    assert_eq!(runs(&m.checked("review", false, ok(), &config)), ["tests"]);
}

#[test]
fn a_risk_that_was_left_is_still_there_after_another_check_runs_again() {
    let config = ProjectConfig { max_rounds: 0, auto_approve: true, ..config() };
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, found(NoteKind::Risk, "a.go:1 bug"), &config);
    m.checked("tests", true, broken(), &config);
    m.drafted(changes(), None, &config);
    assert_eq!(runs(&m.check_again(revision(&m), false, &config).unwrap()), ["tests"]);
    assert_eq!(m.checked("tests", true, ok(), &config), [DRAFT]);
    assert_eq!(m.drafted(changes(), None, &config), [], "it is not approved by itself");
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, UNRESOLVED));
}

#[test]
fn all_the_checks_run_again_if_the_files_changed() {
    let config = config();
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, ok(), &config);
    m.checked("tests", true, broken(), &config);
    m.drafted(changes(), None, &config);
    assert_eq!(runs(&m.check_again(revision(&m), true, &config).unwrap()), ["review"]);
    assert!(!m.is_reviewed(), "it was about the other files");
}

#[test]
fn only_a_check_that_could_not_run_runs_again() {
    let config = only(StepKind::Review);
    let mut m = begin("p");
    assert!(m.check_again(revision(&m), false, &config).is_err(), "it still works");
    finish(&mut m, "done", &config);
    m.checked("review", false, ok(), &config);
    m.drafted(changes(), None, &config);
    let before = m.clone();
    assert!(!m.flow().can_check_again());
    assert!(m.check_again(revision(&m), false, &config).is_err());
    assert_eq!(m, before);
}

#[test]
fn follow_ups_need_new_checks_and_a_new_approval() {
    let config = ProjectConfig {
        auto_approve: true,
        max_rounds: 0,
        clear: false,
        next: false,
        ..only(StepKind::Review)
    };
    let risk = || found(NoteKind::Risk, "unresolved");
    let mut m = begin("original task");
    finish(&mut m, "first result", &config);
    m.checked("review", false, risk(), &config);
    m.drafted(changes(), None, &config);
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, UNRESOLVED));
    let old = revision(&m);
    for nothing in ["", "  ", "/compact", "/compact keep it", "/clear"] {
        m.prompted(nothing);
        assert_eq!((stage(&m), revision(&m)), (Stage::Approval, old), "{nothing:?}");
    }
    m.prompted("first follow-up");
    assert_eq!((stage(&m), reason(&m)), (Stage::Continuing, ""));
    assert!(m.approve(old, vec![], &config).is_err(), "it was withdrawn");

    assert_eq!(m.turn_ended(true, &config), [], "it waits for the user");
    assert_eq!(stage(&m), Stage::Stopped);
    let first = revision(&m);
    m.prompted("second follow-up");
    assert!(m.decide_checks(first, true, &config).is_err(), "it was about the other turn");
    m.turn_ended(true, &config);
    let second = revision(&m);
    assert_ne!(first, second);
    assert_eq!(runs(&m.decide_checks(second, true, &config).unwrap()), ["review"]);
    assert_eq!(m.request(), "original task\n\nfirst follow-up\n\nsecond follow-up");
    assert_eq!(m.flow().round, 0, "all the rounds again");
    assert!(m.decide_checks(second, true, &config).is_err(), "it was already decided");
    m.checked("review", false, risk(), &config);
    m.drafted(changes(), None, &config);
    assert_eq!(reason(&m), UNRESOLVED);

    // Everything is there after a restart.
    m.prompted("another follow-up");
    m.turn_ended(true, &config);
    let saved = serde_json::to_string(&m).unwrap();
    let mut m: Machine = serde_json::from_str(&saved).unwrap();
    assert_eq!((m.resume(vec![], &config), stage(&m)), (vec![], Stage::Stopped));
    assert_eq!(m.decide_checks(revision(&m), false, &config).unwrap(), [DRAFT]);
    m.drafted(changes(), None, &config);
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, SKIPPED), "even when it approves by itself");
    let mut m: Machine = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
    assert_eq!((m.resume(vec![], &config), reason(&m)), (vec![], SKIPPED));
    let actions = m.approve(revision(&m), m.proposed(), &config).unwrap();
    assert!(matches!(actions[..], [Action::Commit(_)]));
    assert_eq!(m.committed(&config), [Action::Done]);
}

#[test]
fn a_question_about_the_result_does_not_change_the_approval() {
    let config = only(StepKind::Review);
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, ok(), &config);
    m.drafted(changes(), Some("api: git failed".into()), &config);
    m.prompted("why did you do that?");
    assert!(m.is_question());
    assert_eq!(m.turn_ended(false, &config), []);
    assert_eq!((stage(&m), reason(&m), m.flow().repos.len()), (Stage::Approval, "api: git failed", 1));
    m.prompted("change it");
    m.turn_ended(true, &config);
    assert_eq!(stage(&m), Stage::Stopped);
    // If the session says that it finished there is nothing to ask.
    m.prompted("and this");
    assert_eq!(runs(&finish(&mut m, "changed", &config)), ["review"]);
    assert_eq!(m.flow().summary.as_deref(), Some("changed"));
}

#[test]
fn a_message_during_the_checks_starts_them_again() {
    let config = config();
    let mut m = begin("p");
    finish(&mut m, "done", &config);
    m.checked("review", false, ok(), &config);
    assert_eq!(m.prompted("one more thing"), [Action::StopAgents]);
    assert_eq!(stage(&m), Stage::Continuing);
    assert_eq!(m.checked("tests", true, ok(), &config), [], "it was stopped");
    let actions = m.turn_ended(true, &config);
    assert_eq!((runs(&actions), m.flow().summary.as_deref()), (vec!["review"], Some("done")));
    assert_eq!(m.request(), "p\n\none more thing");
}

#[test]
fn the_end_of_an_earlier_turn_says_nothing() {
    let config = config();
    let (mut m, _) = Machine::start("s1".into(), 1, "p".into());
    m.turn_ended(true, &config);
    assert_eq!((stage(&m), m.unsent()), (Stage::Working, Some(&Message::Task("p".into()))));
    m.prompted("p");
    assert_eq!(m.unsent(), None);
    // What it said before the user went on does not count.
    m.ready("done", None).unwrap();
    m.prompted("wait, also this");
    m.turn_ended(true, &config);
    assert_eq!(stage(&m), Stage::Stopped);
}

#[test]
fn asks_about_what_nobody_has_seen() {
    let config = ProjectConfig { auto_approve: true, checks: vec![], ..config() };
    let drafted = |repos, problem: Option<&str>| {
        let mut m = begin("p");
        assert_eq!(finish(&mut m, "done", &config), [DRAFT], "without checks");
        m.drafted(repos, problem.map(str::to_owned), &config);
        m
    };
    assert_eq!(stage(&drafted(changes(), None)), Stage::Committing);
    assert_eq!(reason(&drafted(changes(), Some("git failed"))), "git failed");
    assert_eq!(reason(&drafted(vec![repo(&[("a", Before::Partly)])], None)), MIXED);
    let trace = Trace { place: TracePlace::Branch, text: "bcode/x".into() };
    let traced = RepoChanges { traces: vec![trace], ..repo(&[("a", Before::No)]) };
    assert_eq!(reason(&drafted(vec![traced], None)), TRACES);
    // What is as it was stays out.
    let m = drafted(vec![repo(&[("old", Before::Yes), ("new", Before::No)])], None);
    assert_eq!(stage(&m), Stage::Committing);
    assert_eq!(m.proposed()[0].leave_out, ["old"]);
    assert_eq!(stage(&drafted(vec![repo(&[("old", Before::Yes)])], None)), Stage::Clearing);

    let mut m = Machine::adopt("s1".into(), 1, " fixed it ", None);
    assert_eq!(m.flow().summary.as_deref(), Some("fixed it"));
    assert_eq!(m.clone().resume(vec![], &config), [DRAFT]);
    assert_eq!(m.turn_ended(true, &config), [DRAFT]);
    m.drafted(changes(), None, &config);
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, UNSEEN));
}

#[test]
fn a_commit_that_fails_goes_back_to_the_user() {
    let config = config();
    let mut m = begin("p");
    m.turn_ended(true, &config);
    m.decide_checks(revision(&m), false, &config).unwrap();
    m.drafted(changes(), None, &config);
    let shown = revision(&m);
    m.approve(shown, m.proposed(), &config).unwrap();
    assert!(m.approve(shown, vec![], &config).is_err(), "only once");
    let done = RepoChanges { commit: Some("abc".into()), ..repo(&[]) };
    m.back_to_approval(vec![done, repo(&[("b", Before::No)])], "web: a hook failed".into());
    assert_eq!((stage(&m), reason(&m)), (Stage::Approval, "web: a hook failed"));
    assert_eq!(m.proposed().len(), 1, "what was committed is not committed again");
    assert!(m.approve(shown, vec![], &config).is_err());
    m.approve(revision(&m), m.proposed(), &config).unwrap();
}

#[test]
fn nothing_to_commit_is_not_a_commit() {
    let config = config();
    let mut m = begin("p");
    m.turn_ended(true, &config);
    m.decide_checks(revision(&m), false, &config).unwrap();
    m.drafted(vec![], None, &config);
    assert_eq!(m.approve(revision(&m), vec![], &config).unwrap(), [Action::Clear]);

    let config = ProjectConfig { clear: false, ..config };
    let mut m = begin("p");
    m.turn_ended(true, &config);
    m.decide_checks(revision(&m), false, &config).unwrap();
    m.drafted(vec![], None, &config);
    assert_eq!(m.approve(revision(&m), vec![], &config).unwrap(), [Action::Next]);
}

#[test]
fn the_end_of_the_session_is_told_only_if_it_had_something_to_do() {
    let config = config();
    let mut m = begin("p");
    m.session_ended();
    assert_eq!((stage(&m), reason(&m)), (Stage::Stopped, ENDED));
    // It was resumed.
    m.prompted("go on");
    assert_eq!((stage(&m), reason(&m)), (Stage::Working, ""));
    assert_eq!(m.session_resumed(), []);
    finish(&mut m, "x", &config);
    m.session_ended();
    assert_eq!(stage(&m), Stage::Checking);
    // What it was not told waits for it.
    let actions = m.checked("review", false, found(NoteKind::Risk, "bug"), &config);
    m.session_ended();
    assert_eq!((stage(&m), m.session_resumed()), (Stage::Stopped, actions));
    assert_eq!(stage(&m), Stage::Fixing);
}

#[test]
fn goes_on_after_a_restart() {
    let config = config();
    let (mut m, _) = Machine::start("s1".into(), 1, "p".into());
    let task = Action::Send(Message::Task("p".into()));
    assert_eq!(m.resume(vec![], &config), [task], "it was not received");
    m.prompted("p");
    assert_eq!(m.resume(vec![], &config), [Action::Send(Message::Continue)]);
    m.prompted("continue");
    m.ready("done", None).unwrap();
    assert_eq!(runs(&m.clone().resume(vec![], &config)), ["review"], "it was about to end its turn");
    m.turn_ended(true, &config);

    // Only what did not answer runs again.
    let two = ProjectConfig {
        checks: vec![vec![Step::new(StepKind::Review), Step::new(StepKind::Tests)]],
        ..config.clone()
    };
    let mut m = begin("p");
    finish(&mut m, "done", &two);
    m.set_agent("review", "a1");
    m.set_agent("tests", "a2");
    m.checked("review", false, ok(), &two);
    // Even if the settings changed.
    let actions = m.resume(vec![], &config);
    assert_eq!(runs(&actions), ["tests"]);
    assert_eq!(m.flow().checks[1].agent, None);
    assert_eq!(m.checked("tests", true, ok(), &two), [DRAFT]);
    assert_eq!(m.resume(vec![], &config), [DRAFT]);
    m.drafted(changes(), None, &config);
    assert_eq!(m.resume(vec![], &config), []);
    let commits = m.proposed();
    m.approve(revision(&m), commits.clone(), &config).unwrap();
    assert_eq!(m.resume(commits.clone(), &config), [Action::Commit(commits)]);
    m.committed(&config);
    assert_eq!(m.resume(vec![], &config), [Action::Clear]);
}

#[test]
fn compacts_what_uses_much_of_its_context() {
    assert!(!wants_compaction(Some(50), Some(30.)), "under the threshold");
    assert!(wants_compaction(Some(50), Some(80.)), "over the threshold");
    assert!(wants_compaction(Some(0), Some(0.)) && wants_compaction(Some(0), None), "always");
    assert!(!wants_compaction(None, Some(99.)), "off");
    assert!(!wants_compaction(Some(50), None), "unknown");
}

/// Only that the review says so does not mean that it looked.
#[test]
fn what_a_review_did_not_open_is_up_to_the_user() {
    let config = ProjectConfig { auto_approve: true, ..only(StepKind::Review) };
    let mut m = begin("do X");
    finish(&mut m, "did X", &config);
    let outcome = Outcome { unread: vec!["a.rs".into(), "b.rs".into()], ..ok() };
    m.checked("review", false, outcome, &config);
    m.drafted(vec![repo(&[("a.rs", Before::No)])], None, &config);
    let flow = m.flow();
    assert_eq!((flow.stage, flow.checks[0].unread.len()), (Stage::Approval, 2));
    let reason = "The check \"review\" did not look at 2 of the files that changed.";
    assert_eq!(flow.reason.as_deref(), Some(reason));

    // The next time it does.
    m.reject(m.flow().revision, "again").unwrap();
    m.prompted("again");
    finish(&mut m, "did X", &config);
    m.checked("review", false, ok(), &config);
    let actions = m.drafted(vec![repo(&[("a.rs", Before::No)])], None, &config);
    assert!(matches!(actions[..], [Action::Commit(_)]), "{actions:?}");
}

#[test]
fn what_a_check_could_not_do_only_stops_what_goes_on_by_itself() {
    for (auto_approve, reason) in [(true, Some(DENIED)), (false, None)] {
        let config = ProjectConfig { auto_approve, ..only(StepKind::Review) };
        let mut m = begin("do X");
        finish(&mut m, "did X", &config);
        m.checked("review", false, Outcome { denied: vec!["Bash: make".into()], ..ok() }, &config);
        m.drafted(vec![repo(&[("a.rs", Before::No)])], None, &config);
        assert_eq!((m.flow().stage, m.flow().reason.as_deref()), (Stage::Approval, reason));
        assert_eq!(m.flow().checks[0].denied, ["Bash: make"]);
    }
}

#[test]
fn a_stage_goes_on_by_itself_until_it_is_done() {
    let config = ProjectConfig { auto_approve: true, clear: false, next: false, ..only(StepKind::Tests) };
    let (mut m, actions) = Machine::stage(PlanRef::stage("m9", "api"), 1, "do X".into(), vec![]);
    assert_eq!(actions, [Action::Send(Message::Task("do X".into()))]);
    assert_eq!((m.flow().id.as_str(), &m.flow().session), ("m9/api", &None));
    m.prompted("do X");
    finish(&mut m, "did X", &config);
    m.checked("tests", true, ok(), &config);
    let actions = m.drafted(changes(), None, &config);
    assert!(matches!(actions[..], [Action::Commit(_)]), "{actions:?}");
    assert_eq!(m.committed(&config), [Action::Done]);
}

#[test]
fn a_checkpoint_only_checks() {
    let config = ProjectConfig { auto_approve: true, clear: false, next: false, ..only(StepKind::Tests) };
    let (mut m, actions) =
        Machine::checkpoint(PlanRef::stage("m9", "both"), 1, "Both".into(), &config, vec![]);
    assert!(matches!(&actions[..], [Action::Check(steps), Action::Compact] if steps.len() == 1));
    m.checked("tests", true, ok(), &config);
    // Nobody has anything to commit.
    assert_eq!(m.drafted(vec![], None, &config), [Action::Done]);

    // Nobody corrects it either.
    let config = ProjectConfig { max_rounds: 0, ..config.clone() };
    let (mut m, _) = Machine::checkpoint(PlanRef::stage("m9", "both"), 1, "Both".into(), &config, vec![]);
    m.checked("tests", true, found(NoteKind::Risk, "broken"), &config);
    assert_eq!(m.drafted(vec![], None, &config), []);
    assert_eq!((stage(&m), m.flow().reason.as_deref()), (Stage::Approval, Some(UNRESOLVED)));
}

///, without what is about the engine.
#[test]
fn stopped_work_goes_on_where_it_was() {
    let config = only(StepKind::Tests);
    // Nobody said that it was done: whoever takes it is told to go on.
    let mut m = begin("do X");
    assert_eq!(m.pause("Cancelled.").unwrap(), [Action::StopAgents]);
    assert_eq!((stage(&m), m.flow().reason.as_deref()), (Stage::Stopped, Some("Cancelled.")));
    assert_eq!(m.go_on(None, &config), [Action::Send(Message::Continue)]);
    assert_eq!(stage(&m), Stage::Working);

    // It was done: only the checks are missing.
    m.prompted("go on");
    finish(&mut m, "did X", &config);
    m.pause("").unwrap();
    assert!(matches!(m.go_on(None, &config)[0], Action::Check(_)));

    // It was not told yet.
    m.checked("tests", true, found(NoteKind::Risk, "broken"), &config);
    let fix = m.unsent().cloned().unwrap();
    m.pause("").unwrap();
    assert_eq!(m.go_on(None, &config), [Action::Send(fix)]);
    assert_eq!(stage(&m), Stage::Fixing);
    assert_eq!(m.go_on(None, &config), [], "only if it stopped");

    // The task is another one.
    m.pause("").unwrap();
    assert_eq!(m.go_on(Some("do Y".into()), &config), [Action::Send(Message::Task("do Y".into()))]);
    assert_eq!((m.request(), m.flow().round), ("do Y".into(), 0));
}

#[test]
fn what_is_being_committed_does_not_stop() {
    let config = config();
    let mut m = begin("do X");
    finish(&mut m, "did X", &ProjectConfig { checks: vec![], ..config.clone() });
    m.drafted(changes(), None, &config);
    m.approve(m.flow().revision, m.proposed(), &config).unwrap();
    assert!(m.pause("").unwrap_err().to_string().contains("being committed"));
}

/// A review that found these risks, with a verdict that says so.
fn risks(titles: &[&str]) -> Outcome {
    let mut notes: Vec<_> = titles.iter().map(|title| note(NoteKind::Risk, title)).collect();
    notes.push(note(NoteKind::ResultFail, "looked at it"));
    judge(&AgentStatus::Done, notes).unwrap()
}

/// A flow whose review found `bug` after its rounds were used up: it waits
/// for the user.
fn waiting_with(bug: &str, config: &ProjectConfig) -> Machine {
    let mut m = begin("p");
    finish(&mut m, "did X", config);
    m.checked("review", false, risks(&[bug]), config);
    m.prompted("the correction");
    finish(&mut m, "fixed", config);
    assert_eq!(m.checked("review", false, risks(&[bug]), config), [DRAFT]);
    assert_eq!(m.drafted(changes(), None, config), []);
    assert_eq!((stage(&m), m.flow().round), (Stage::Approval, 1));
    m
}

/// The end of a plan, after a stage whose risks the user answered.
fn plan_end(settled: Vec<Settled>, config: &ProjectConfig) -> Machine {
    let (end, actions) = Machine::checkpoint(PlanRef::stage("m1", "end"), 1, "all".into(), config, settled);
    assert!(actions.contains(&Action::Check(vec![Step::new(StepKind::Review)])), "{actions:?}");
    end
}

fn config_rounds() -> ProjectConfig {
    ProjectConfig { auto_approve: false, max_rounds: 1, ..only(StepKind::Review) }
}

#[test]
fn a_risk_the_user_approved_is_not_asked_again_even_when_reworded() {
    let config = config_rounds();
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    let revision = revision(&m);
    m.approve(revision, vec![], &config).unwrap();
    assert_eq!(m.settled().len(), 1);
    assert_eq!(m.settled()[0].answer, "approved");

    // The reviewer refers to it by its id, in the same file, in other words.
    let id = m.settled()[0].id.clone();
    let mut end = plan_end(m.settled().to_vec(), &config);
    let reworded = format!("{id} a.go:1 lock held while it sends");
    assert_eq!(end.checked("review", false, risks(&[&reworded]), &config), [DRAFT]);
    assert_eq!((stage(&end), end.flow().round), (Stage::Drafting, 0), "no round is spent");
    // Without the id, the same words, case and punctuation still count.
    let mut end = plan_end(m.settled().to_vec(), &config);
    assert_eq!(end.checked("review", false, risks(&["A.go:1: The lock is held!"]), &config), [DRAFT]);
    assert_eq!(end.flow().round, 0);
}

#[test]
fn the_id_of_a_settled_risk_is_enough_in_the_same_file_only() {
    let config = config_rounds();
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    let revision = revision(&m);
    m.approve(revision, vec![], &config).unwrap();
    let id = m.settled()[0].id.clone();
    let mut end = plan_end(m.settled().to_vec(), &config);
    let elsewhere = format!("{id} b.go:1 something else");
    assert!(matches!(
        end.checked("review", false, risks(&[&elsewhere]), &config)[..],
        [Action::Send(Message::Fix { .. })]
    ));
}

#[test]
fn a_new_risk_next_to_a_settled_one_still_stops_and_is_the_only_one_sent() {
    let config = config_rounds();
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    let revision = revision(&m);
    m.approve(revision, vec![], &config).unwrap();
    let mut end = plan_end(m.settled().to_vec(), &config);
    let both = risks(&["a.go:1 the lock is held", "a.go:2 a new mistake"]);
    let actions = end.checked("review", false, both, &config);
    let [Action::Send(Message::Fix { findings, .. })] = &actions[..] else { panic!("{actions:?}") };
    assert!(findings.contains("a new mistake") && !findings.contains("the lock is held"), "{findings}");
    assert_eq!((stage(&end), end.flow().round), (Stage::Fixing, 1), "a new risk spends a round");
}

#[test]
fn an_agent_or_a_message_cannot_settle_a_risk() {
    let config = config_rounds();
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    assert!(m.settled().is_empty(), "waiting for the user is not an answer");
    // A follow-up is more work, not an approval: the risk is checked again.
    m.prompted("go on, that is fine");
    assert!(m.settled().is_empty());
    // Rejected with words: a request for a fix.
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    m.reject(revision(&m), "fix it").unwrap();
    assert!(m.settled().is_empty());
    // A new note that names the id of nothing settled does not hide a risk.
    let id = id_of("a.go", "the lock is held");
    let mut end = plan_end(vec![], &config);
    let actions = end.checked("review", false, risks(&[&format!("{id} a.go:1 another bug")]), &config);
    assert!(matches!(actions[..], [Action::Send(Message::Fix { .. })]), "{actions:?}");
}

#[test]
fn settled_risks_survive_a_restart_and_old_flows_still_load() {
    let config = config_rounds();
    let mut m = waiting_with("a.go:1 the lock is held", &config);
    let revision = revision(&m);
    m.approve(revision, vec![], &config).unwrap();
    let saved = serde_json::to_string(&m).unwrap();
    let m: Machine = serde_json::from_str(&saved).unwrap();
    assert_eq!(m.settled().len(), 1);
    let mut end = plan_end(m.settled().to_vec(), &config);
    assert_eq!(end.checked("review", false, risks(&["a.go:1 the lock is held"]), &config), [DRAFT]);
    assert_eq!(end.flow().round, 0);

    // A flow saved before there were settled risks.
    let mut old = serde_json::to_value(&m).unwrap();
    old.as_object_mut().unwrap().remove("settled");
    let old: Machine = serde_json::from_value(old).unwrap();
    assert!(old.settled().is_empty());
}

/// A flow that corrects what its review found.
fn fixing(titles: &[&str], config: &ProjectConfig) -> Machine {
    let mut m = begin("p");
    finish(&mut m, "did X", config);
    let actions = m.checked("review", false, risks(titles), config);
    assert!(matches!(actions[..], [Action::Send(Message::Fix { .. })]), "{actions:?}");
    m.prompted("the correction");
    m
}

const LOCK: &str = "a.go:1 the lock is held";

fn lock_id() -> String {
    id_of("a.go", "the lock is held")
}

#[test]
fn a_dismissed_risk_that_is_not_repeated_waits_for_the_user_without_another_round() {
    let config = config_rounds();
    let mut m = fixing(&[LOCK], &config);
    m.dismiss(&lock_id().to_lowercase(), " it is freed\nat a.go:9 ").unwrap();
    assert!(m.open_risks().is_empty() && m.settled().is_empty());
    assert_eq!(
        m.dismissed_brief(),
        format!("- {}: {LOCK} (the author says: it is freed at a.go:9)", lock_id())
    );
    finish(&mut m, "nothing to fix", &config);
    assert_eq!(m.checked("review", false, ok(), &config), [DRAFT]);
    assert_eq!(m.drafted(changes(), None, &config), []);
    assert_eq!((stage(&m), m.flow().round, reason(&m)), (Stage::Approval, 1, ""));
    assert_eq!(m.flow().dismissed[0].reason, "it is freed\nat a.go:9");
}

#[test]
fn a_dismissed_risk_that_is_repeated_is_a_risk_again() {
    let config = ProjectConfig { max_rounds: 2, ..config_rounds() };
    for again in [format!("{} a.go:4 it blocks the others", lock_id()), "A.go:1: The lock is held!".into()] {
        let mut m = fixing(&[LOCK], &config);
        m.dismiss(&lock_id(), "it is freed").unwrap();
        finish(&mut m, "nothing to fix", &config);
        let actions = m.checked("review", false, risks(&[&again]), &config);
        assert!(matches!(actions[..], [Action::Send(Message::Fix { .. })]), "{actions:?}");
        assert_eq!((m.flow().dismissed.len(), m.open_risks().len()), (0, 1), "{again}");
        // It can be dismissed again, by the id that it has now.
        let id = m.open_risks()[0].id.clone();
        m.dismiss(&id, "it is freed").unwrap();
        assert!(!m.flow().dismissed[0].title.contains(&lock_id()));
    }
}

#[test]
fn only_an_open_risk_is_dismissed_and_with_a_reason() {
    let config = config_rounds();
    let mut m = fixing(&[LOCK], &config);
    let error = |m: &mut Machine, id: &str, reason: &str| m.dismiss(id, reason).unwrap_err().to_string();
    assert!(error(&mut m, &lock_id(), " \n").contains("say why"));
    assert!(error(&mut m, "R000000", "no").contains("not an open risk"));
    m.dismiss(&lock_id(), "it is freed").unwrap();
    assert!(error(&mut m, &lock_id(), "again").contains("not an open risk"));
    finish(&mut m, "fixed", &config);
    assert!(error(&mut m, &lock_id(), "late").contains("not an open risk"), "the checks already run");
}

#[test]
fn a_test_that_fails_is_not_dismissed() {
    let config = ProjectConfig { max_rounds: 1, ..only(StepKind::Tests) };
    let failing = |verdict| {
        let mut m = begin("p");
        finish(&mut m, "did X", &config);
        let notes = vec![note(NoteKind::Risk, LOCK), note(verdict, "12 pass")];
        m.checked("tests", true, judge(&AgentStatus::Done, notes).unwrap(), &config);
        m.dismiss(&lock_id(), "it is freed")
    };
    assert!(failing(NoteKind::ResultFail).unwrap_err().to_string().contains("a test that fails"));
    assert!(failing(NoteKind::ResultOk).is_ok(), "the tests pass: it is a judgment");
}

#[test]
fn a_dismissed_risk_stops_the_automatic_approval() {
    let config = ProjectConfig { auto_approve: true, ..config_rounds() };
    for dismissed in [false, true] {
        let mut m = fixing(&[LOCK], &config);
        if dismissed {
            m.dismiss(&lock_id(), "it is freed").unwrap();
        }
        finish(&mut m, "done", &config);
        m.checked("review", false, ok(), &config);
        m.drafted(changes(), None, &config);
        assert_eq!(stage(&m) == Stage::Approval, dismissed);
        assert_eq!(reason(&m), if dismissed { DISMISSED } else { "" });
    }
}

#[test]
fn the_answer_of_the_user_takes_the_place_of_a_dismissal() {
    let config = config_rounds();
    let mut m = fixing(&[LOCK], &config);
    m.ask_risks(7, 0, &[lock_id()]).unwrap();
    m.dismiss(&lock_id(), "it is freed").unwrap();
    assert!(m.answered(7, &[0], "leave it"));
    assert_eq!((m.settled().len(), m.flow().dismissed.len()), (1, 0));
}

#[test]
fn a_turn_that_ends_with_background_work_is_not_the_end_of_the_work() {
    let mut m = begin("add the endpoint");
    assert!(m.waits_on_background(), "it works on its task");
    // Said that it is done: nothing waits for the background work any more.
    m.ready("did it", None).unwrap();
    assert!(!m.waits_on_background());
    // Checks are running: no turn of the session waits for them.
    let mut m = begin("add the endpoint");
    m.ready("did it", None).unwrap();
    m.turn_ended(true, &config());
    assert!(!m.waits_on_background());
}

#[test]
fn a_round_without_a_review_forgets_the_one_before() {
    let mut m = Machine::adopt("s1".into(), 1, "first", Some(" look at the token "));
    assert_eq!(m.flow().review.as_deref(), Some("look at the token"));
    m.ready("second", None).unwrap();
    assert_eq!(m.flow().review, None);
    m.ready("third", Some("look here")).unwrap();
    assert_eq!(m.flow().review.as_deref(), Some("look here"));
}
