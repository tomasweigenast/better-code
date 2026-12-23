//! The core stops at any moment: nothing is lost, and nothing is done twice.

use super::*;

const TWO: &str = "
name: orders
defaults: {executor: headless, checks: [tests], on_done: ask}
finish: [commit, merge, tests, clean]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: filter, prompt: do the filter, commit: {message: 'feat: filter'}}
  - {id: page, prompt: do the page, folders: [web], depends_on: [endpoint, filter], commit: {message: 'feat: page'}}
";

/// TestStatePersistence, TestEngineHeadlessRetryUsesUnconfirmedWork and
/// TestEngineRetryAfterRestartRechecksConfirmedWork of the Go version.
#[test]
fn a_plan_goes_on_wherever_the_core_stopped() {
    let mut w = Work::new();
    let plan = w.submit(TWO);
    w.restart();
    assert_eq!(w.c.snapshot().plans, std::slice::from_ref(&plan));
    plan.id.clone_into(&mut w.plan);
    w.c.ok(w.start_again());

    // While they work.
    let agents = ["endpoint", "filter"].map(|stage| w.worker(stage, "implement"));
    w.change("endpoint", &[("api/old.txt", "one\nendpoint\nthree\n")]);
    w.restart();
    let again = w.worker("endpoint", "implement");
    assert_ne!(again.id, agents[0].id);
    assert!(w.brief(&again).contains("api/old.txt"), "with what there was");
    w.finishes(&again, "did endpoint");
    w.does("filter", &[("api/old.txt", "one\nfilter\nthree\n")]);

    // While they are checked, and while they wait for the user.
    w.worker("endpoint", "tests");
    w.restart();
    for stage in ["endpoint", "filter"] {
        w.checks(stage, "tests", true);
        w.approval(stage);
    }
    w.restart();
    for stage in ["endpoint", "filter"] {
        let flow = w.approval(stage);
        w.c.ok(Work::approve(&flow));
    }

    // In the middle of a conflict.
    w.worker("page", "merge");
    w.change("page", &[("api/old.txt", "one\nendpoint\nfilter\nthree\n")]);
    w.restart();
    w.stage("page", StageStatus::Running);
    let solvers = w.c.snapshot().agents.iter().filter(|agent| agent.role == "merge").count();
    assert_eq!(solvers, 1, "it had solved it, so nobody else does");
    assert_eq!(fs::read_to_string(w.tree("page", "api/old.txt")).unwrap(), "one\nendpoint\nfilter\nthree\n");
    let log = git(&w.core, &format!("worktrees/{}/page/api", w.plan), &["log", "--merges", "--format=%s"]);
    assert_eq!(log, "Merge feat: filter");
    w.does("page", &[("web/new.txt", "new\n")]);
    w.checks("page", "tests", true);
    let flow = w.approval("page");
    w.c.ok(Work::approve(&flow));

    // In the tests of the end.
    w.worker("end", "tests");
    let before = w.log("api", "main");
    w.restart();
    assert_eq!(w.log("api", "main"), before, "nothing moved");
    w.checks("end", "tests", true);
    let done = w.is_done();
    w.restart();
    assert_eq!(w.c.snapshot().plans, [done]);
    assert_eq!(w.log("web", "main"), ["feat: page", "first"]);
    let log = w.log("api", "main");
    assert_eq!(log.iter().filter(|title| title.starts_with("Merge")).count(), 1, "{log:?}");
    assert_eq!(w.show("api", "main:old.txt"), "one\nendpoint\nfilter\nthree");
    w.no_traces();
}

#[test]
fn an_end_that_failed_waits_for_the_user() {
    let mut w = Work::new();
    w.write("api/new.txt", "mine\n");
    w.start(
        "name: orders\nstages: [{id: a, prompt: x, commit: {message: 'feat: a'}}]\nfinish: [commit, merge]\n",
    );
    w.does("a", &[("api/new.txt", "new\n")]);
    let why = w.fails(FinishKind::Integrate);
    w.restart();
    assert_eq!(w.fails(FinishKind::Integrate), why);
    fs::remove_file(w.core.path("api/new.txt")).unwrap();
    w.c.ok(w.retry(None));
    w.is_done();
    assert_eq!(w.log("api", "main"), ["feat: a", "first"]);
}
