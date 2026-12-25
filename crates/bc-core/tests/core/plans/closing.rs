//! The end of a plan: in every repository or in none.

use std::os::unix::fs::PermissionsExt;

use super::*;

const TWO: &str = "
name: orders
title: Order history
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, folders: [web], commit: {message: 'feat: page'}}
";

fn done(finish: &str) -> Work {
    let mut w = Work::new();
    w.start(&format!("{TWO}finish: {finish}\n"));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    w.does("page", &[("web/new.txt", "new\n")]);
    w
}

/// Of the goal: stages at the same time, one that crosses both repositories, a
/// conflict and a question.
#[test]
fn a_plan_of_two_repositories_ends_in_both() {
    let mut w = Work::new();
    // The user goes on with something else.
    w.write("api/mine.txt", "mine\n");
    let plan = w.start(
        "
name: orders
title: Order history
max_parallel: 3
conflict_agent: {backend: claude}
stages:
  - {id: contract, prompt: write the types, folders: [api, web], commit: {messages: {api: 'feat: api types', web: 'feat: web types'}}}
  - {id: endpoint, prompt: do the endpoint, depends_on: [contract], commit: {message: 'feat: endpoint'}}
  - {id: filter, prompt: do the filter, depends_on: [contract], commit: {message: 'feat: filter'}}
  - {id: page, prompt: do the page, folders: [web], depends_on: [contract], commit: {message: 'feat: page'}}
  - {id: together, kind: checkpoint, depends_on: [endpoint, filter, page], checks: [tests]}
merge: {instructions: keep the order}
",
    );
    assert_eq!((plan.status, plan.repos.len()), (PlanStatus::Running, 2));
    let contract = w.does("contract", &[("api/types.txt", "api\n"), ("web/types.txt", "web\n")]);
    assert_eq!(contract.cwd, w.tree("contract", "api"));
    let brief = w.brief(&contract);
    let web = format!("- web: {}", w.tree("contract", "web").display());
    for text in ["write the types", &web, "read-only", "- docs: ", "bcode ready"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }

    // All at the same time, with what the first one did.
    let agents = ["endpoint", "filter", "page"].map(|stage| w.worker(stage, "implement"));
    assert_eq!(fs::read_to_string(w.tree("page", "api/types.txt")).unwrap(), "api\n", "to see it");
    w.change("endpoint", &[("api/old.txt", "one\nendpoint\nthree\n")]);
    w.change("filter", &[("api/old.txt", "one\nfilter\nthree\n")]);
    w.change("page", &[("web/page.txt", "page\n")]);
    agents.iter().for_each(|agent| w.finishes(agent, "did it"));

    // The checkpoint puts them together first.
    let solver = w.worker("together", "merge");
    let brief = w.brief(&solver);
    for text in ["- old.txt", "keep the order", "feat: filter"] {
        assert!(brief.contains(text), "no {text:?} in {brief}");
    }
    assert_eq!(solver.cwd, w.tree("together", "api"));
    let choices = Choices { options: vec!["both".into(), "one".into()], recommended: 0, many: false };
    let ask = Request::Ask {
        origin: Work::by(&solver),
        text: "Which?".into(),
        choices: Some(choices),
        risks: None,
    };
    let question = w.c.question(ask);
    assert_eq!((question.project, question.agent.as_ref()), (w.project.id, Some(&solver.id)));
    w.c.ok(Request::Answer { question: question.id, answer: Answer::option(0) });
    // The first one leaves a mark, so there is another.
    w.change("together", &[("api/old.txt", "one\n<<<<<<< HEAD\nendpoint\n=======\nthree\n")]);
    w.ends(&solver);
    let solver = w.next(&solver);
    assert!(w.brief(&solver).contains("left these unresolved"));
    w.change("together", &[("api/old.txt", "one\nendpoint\nfilter\nthree\n")]);
    w.ends(&solver);
    let tests = w.worker("together", "tests");
    let brief = w.brief(&tests);
    assert!(brief.contains("do the endpoint") && brief.contains("write the types"), "{brief}");
    w.checks("together", "tests", true);

    // The end does not solve it again: the checkpoint had all.
    w.checks("end", "tests", true);
    let plan = w.is_done();
    assert!(plan.repos.iter().all(|repo| repo.integrated && repo.problem.is_none()), "{plan:?}");
    assert_eq!(w.show("api", "main:old.txt"), "one\nendpoint\nfilter\nthree");
    assert_eq!(fs::read_to_string(w.core.path("web/page.txt")).unwrap(), "page\n", "it is checked out");
    assert_eq!(git(&w.core, "api", &["status", "--porcelain"]), "?? mine.txt");
    assert_eq!(w.log("web", "main"), ["feat: page", "feat: web types", "first"], "nothing to merge");
    let log = w.log("api", "main");
    assert_eq!((log.len(), log[0].starts_with("Merge ")), (5, true), "{log:?}");
    assert_eq!(w.branches("api"), ["main"]);
    w.no_traces();
}

#[test]
fn no_branch_moves_if_the_tests_fail_in_one() {
    let mut w = done("[commit, merge, tests, clean]");
    w.config(|config| config.max_rounds = 1);
    let tests = w.worker("end", "tests");
    let brief = w.brief(&tests);
    assert!(brief.contains("run the whole suite of each repository"), "{brief}");
    assert!(w.brief(&tests).contains("do the page"));
    let plan =
        w.wait(|plan| plan.finish.iter().any(|step| step.agent.is_some() || step.kind == FinishKind::Tests));
    assert_eq!(plan.status, PlanStatus::Closing);
    w.checks("end", "tests", false);
    // Somebody corrects it, where the stages were put together.
    let fixer = w.worker("end", "implement");
    assert!(w.brief(&fixer).contains("tests found a bug"));
    assert_eq!(fixer.cwd, w.tree("_end", "api"));
    w.finishes(&fixer, "I could not");
    w.checks("end", "tests", false);
    let flow = w.approval("end");
    assert!(flow.reason.is_some(), "{flow:?}");
    for repo in ["api", "web"] {
        assert_eq!(w.log(repo, "main"), ["first"]);
    }

    // The user corrects it and says that it is fine.
    let reject =
        Request::Reject { flow: flow.id.clone(), revision: flow.revision, feedback: "add a line".into() };
    w.c.ok(reject);
    let fixer = w.worker("end", "implement");
    assert!(w.brief(&fixer).contains("add a line"));
    w.change("_end", &[("web/new.txt", "new\nline\n")]);
    w.finishes(&fixer, "added it");
    w.checks("end", "tests", true);
    let writer = w.worker("end", "commit");
    let propose = Request::Propose {
        origin: Work::by(&writer),
        repo: Some("web".into()),
        message: "fix: the page has two lines".into(),
    };
    w.c.ok(propose);
    w.ends(&writer);
    w.is_done();
    assert_eq!(w.log("web", "main"), ["fix: the page has two lines", "feat: page", "first"]);
    assert_eq!(w.log("api", "main"), ["feat: endpoint", "first"]);
    w.no_traces();
}

#[test]
fn no_branch_moves_if_something_of_the_user_is_in_the_way() {
    let mut w = done("[commit, merge, clean]");
    w.write("web/new.txt", "mine\n");
    let why = w.fails(FinishKind::Integrate);
    assert!(why.contains("web: main cannot move") && why.contains("new.txt"), "{why}");
    let plan = w.wait(|_| true);
    let problems: Vec<_> = plan.repos.iter().map(|repo| repo.problem.is_some()).collect();
    assert_eq!(problems, [false, true]);
    assert_eq!((w.log("api", "main"), w.log("web", "main")), (vec!["first".into()], vec!["first".into()]));
    assert_eq!(fs::read_to_string(w.core.path("web/new.txt")).unwrap(), "mine\n");

    // The user goes on in the other one, and gets out of the way.
    git(&w.core, "api", &["commit", "-q", "--allow-empty", "-m", "mine"]);
    fs::remove_file(w.core.path("web/new.txt")).unwrap();
    w.c.ok(w.retry(None));
    w.is_done();
    assert_eq!(w.log("api", "main"), ["Merge feat: endpoint", "feat: endpoint", "mine", "first"]);
    assert_eq!(w.log("web", "main"), ["feat: page", "first"]);
    w.no_traces();
}

/// One of the repositories refuses when the other one already moved.
#[test]
fn a_branch_that_moved_goes_back_if_another_one_cannot() {
    let mut w = Work::new();
    let hook = w.core.path("web/.git/hooks/reference-transaction");
    w.start(&format!("{TWO}finish: [commit, merge]\n"));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let page = w.worker("page", "implement");
    w.change("page", &[("web/new.txt", "new\n")]);
    fs::write(&hook, "#!/bin/sh\n[ \"$1\" = prepared ] && grep -q refs/heads/main && exit 1\nexit 0\n")
        .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    w.finishes(&page, "did it");
    let why = w.fails(FinishKind::Integrate);
    assert!(why.contains("web: main did not move"), "{why}");
    for repo in ["api", "web"] {
        assert_eq!(w.log(repo, "main"), ["first"]);
        assert_eq!(git(&w.core, repo, &["status", "--porcelain"]), "");
    }
    fs::remove_file(hook).unwrap();
    w.c.ok(w.retry(None));
    let plan = w.is_done();
    assert!(plan.repos.iter().all(|repo| repo.integrated && repo.problem.is_none()));
    assert_eq!(w.log("api", "main"), ["feat: endpoint", "first"]);
}

#[test]
fn a_trace_stops_the_end_before_any_branch_moves() {
    let mut w = Work::new();
    w.start(&format!("{TWO}finish: [commit, merge]\n"));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    // An agent that commits by itself, against what it was told.
    let page = w.worker("page", "implement");
    w.change("page", &[("web/new.txt", "new\n")]);
    let tree = format!("worktrees/{}/page/web", w.plan);
    git(&w.core, &tree, &["add", "-A"]);
    git(&w.core, &tree, &["commit", "-qm", "feat: x\n\nCo-Authored-By: Claude <noreply@anthropic.com>"]);
    w.finishes(&page, "did it");
    // The user is told, and lets it go on.
    let flow = w.approval("page");
    assert!(flow.reason.as_ref().unwrap().contains("better-code"), "{flow:?}");
    w.c.ok(Work::approve(&flow));
    let why = w.fails(FinishKind::Integrate);
    assert!(why.contains("web: ") && why.contains("commit message"), "{why}");
    assert_eq!(w.log("api", "main"), ["first"]);
}

/// The scripts of `gh` write what they get.
fn with_remotes(w: &Work) {
    for repo in ["api", "web"] {
        let bare = format!("{repo}.git");
        fs::create_dir(w.core.path(&bare)).unwrap();
        git(&w.core, &bare, &["init", "-q", "--bare", "-b", "main"]);
        git(&w.core, repo, &["remote", "add", "origin", w.core.path(&bare).to_str().unwrap()]);
        git(&w.core, repo, &["push", "-q", "origin", "main"]);
    }
    let gh = r#"#!/bin/sh
name=$(basename "$(git remote get-url origin)" .git)
case "$1 $2" in
"pr list") cat "$BC_HOME/pr-$name" 2>/dev/null || echo "[]" ;;
"pr create")
  [ -e "$BC_HOME/broken-$name" ] && { echo "no network" >&2; exit 1; }
  echo "$name: $*" >> "$BC_HOME/gh"
  while [ "$1" != --body-file ]; do shift; done
  cat "$2" >> "$BC_HOME/gh"; echo >> "$BC_HOME/gh"
  echo "[{\"url\":\"https://example.com/$name/1\",\"state\":\"OPEN\"}]" > "$BC_HOME/pr-$name"
  echo "https://example.com/$name/1" ;;
*) echo "what? $*" >&2; exit 1 ;;
esac
"#;
    let gh = gh.replace("$BC_HOME", w.core.path("").to_str().unwrap().trim_end_matches('/'));
    fs::write(w.core.path("bin/gh"), gh).unwrap();
}

#[test]
fn a_pull_request_in_each_repository() {
    let mut w = Work::new();
    with_remotes(&w);
    w.core.touch("broken-web");
    git(&w.core, "web", &["branch", "feat/order-history"]);
    let plan = w.start(&format!("{TWO}finish: [commit, merge, pr, clean]\n"));
    // The same everywhere, although only one had it.
    let targets: Vec<_> = plan.repos.iter().filter_map(|repo| repo.target.as_deref()).collect();
    assert_eq!(targets, ["feat/order-history-2", "feat/order-history-2"]);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    w.does("page", &[("web/new.txt", "new\n")]);
    let why = w.fails(FinishKind::Pr);
    assert!(why.contains("web: ") && why.contains("no network"), "{why}");
    let plan = w.wait(|_| true);
    assert_eq!(plan.repos[0].pr.as_deref(), Some("https://example.com/api/1"));
    fs::remove_file(w.core.path("broken-web")).unwrap();
    w.c.ok(w.retry(None));
    let plan = w.is_done();
    assert_eq!(plan.repos[1].pr.as_deref(), Some("https://example.com/web/1"));

    let calls = w.core.read("gh");
    assert_eq!(calls.matches("api: pr create").count(), 1, "{calls}");
    for text in ["--base main", "--head feat/order-history-2", "Order history", "- feat: endpoint"] {
        assert!(calls.contains(text), "no {text:?} in {calls}");
    }
    for repo in ["api", "web"] {
        assert_eq!(w.log(repo, "main"), ["first"], "only the branch of the PR has it");
        let bare = format!("{repo}.git");
        assert_eq!(w.log(&bare, "feat/order-history-2").len(), 2);
        assert!(w.branches(&bare).iter().all(|branch| !branch.contains("wip")));
    }
    assert!(w.branches("api").contains(&"feat/order-history-2".into()), "it stays");
    w.no_traces();
}

#[test]
fn without_changes_nothing_happens() {
    let mut w = Work::new();
    w.start(&format!("{TWO}finish: [commit, merge, tests, clean]\n"));
    w.does("endpoint", &[]);
    w.does("page", &[]);
    let plan = w.is_done();
    let merge = plan.finish.iter().find(|step| step.kind == FinishKind::Merge).unwrap();
    assert_eq!(merge.detail.as_deref(), Some("The stages changed nothing."));
    assert_eq!(w.log("api", "main"), ["first"]);
    w.no_traces();
}

/// What `clean` must not lose.
#[test]
fn clean_keeps_what_is_nowhere_else() {
    let mut w = done("[commit]");
    let plan = w.is_done();
    let branch = plan.stages[0].branch.clone();
    assert_eq!(branch, "wip/orders-endpoint");
    let cleaned = w.clean(false);
    let kept: Vec<_> = cleaned.kept.iter().map(|kept| (kept.repo.as_str(), kept.branch.as_str())).collect();
    assert_eq!(kept, [("api", "wip/orders-endpoint"), ("web", "wip/orders-page")]);
    assert_eq!(w.branches("api"), ["main", "wip/orders-endpoint"]);
    assert!(!w.tree("endpoint", "api").exists(), "its worktree is not needed");
    // One of them is merged by hand.
    git(&w.core, "api", &["merge", "-q", "wip/orders-endpoint"]);
    let cleaned = w.clean(false);
    assert_eq!((cleaned.kept.len(), cleaned.lost.len()), (1, 0));
    let tip = git(&w.core, "web", &["rev-parse", "wip/orders-page"]);
    let cleaned = w.clean(true);
    assert_eq!((cleaned.kept.len(), cleaned.lost.len()), (0, 1));
    assert_eq!(cleaned.lost[0].commit.as_deref(), Some(&*tip));
    w.no_traces();
}

#[test]
fn what_nobody_committed_is_not_lost() {
    let mut w = Work::new();
    w.start("name: orders\nstages: [{id: endpoint, prompt: do it}]\nfinish: [clean]\n");
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let plan = w.is_done();
    let clean = plan.finish.last().unwrap();
    assert!(clean.detail.as_ref().unwrap().contains("wip/orders-endpoint (api)"), "{clean:?}");
    assert!(plan.stages[0].warnings[0].contains("not committed"));
    let error = w.c.error(w.remove(false));
    assert!(error.contains("nobody committed"), "{error}");
    assert!(w.tree("endpoint", "api/new.txt").exists());
    assert!(matches!(w.c.ask(w.remove(true)), Reply::Cleaned(cleaned) if cleaned.lost.len() == 1));
    assert_eq!(w.c.snapshot().plans, []);
    w.no_traces();
}
