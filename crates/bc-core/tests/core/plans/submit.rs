//! Before a plan starts, and when it is removed.

use super::*;

const ONE: &str = "name: orders\ntitle: Orders\nstages: [{id: endpoint, prompt: do it}]\n";

impl Work {
    fn file(&mut self, plan: &str, file: &str) -> Reply {
        self.c.ask(Request::PlanFile { origin: self.origin(), plan: plan.into(), file: file.into() })
    }

    fn put(&self, plan: &str, file: &str, text: &str) -> Request {
        let (origin, plan, file) = (self.origin(), plan.into(), file.into());
        Request::PutPlanFile { origin, plan, file, text: text.into() }
    }
}

#[test]
fn a_plan_is_checked_before_it_starts() {
    let mut w = Work::new();
    let text = "
name: orders
stages:
  - {id: contract, prompt: x, folders: [api, web]}
  - {id: endpoint, prompt: x, depends_on: [contract]}
  - {id: page, prompt: x, folders: [web], depends_on: [contract]}
";
    let check = w.check(text).unwrap();
    assert_eq!(check.waves, [vec!["contract"], vec!["endpoint", "page"]]);
    assert_eq!(check.order, ["contract", "endpoint", "page"]);
    let error = |w: &mut Work, text: &str| w.check(text).unwrap_err();
    let docs = error(&mut w, "name: a\nstages: [{id: b, prompt: x, folders: [docs]}]\n");
    assert!(docs.contains("docs") && docs.contains("git"), "{docs}");
    let backend = error(&mut w, "name: a\nstages: [{id: b, prompt: x, backend: nobody}]\n");
    assert!(backend.contains("stage b") && backend.contains("nobody"), "{backend}");
    let trace = "name: a\nstages: [{id: b, prompt: x, commit: {message: 'feat: x of better-code'}}]\n";
    assert!(error(&mut w, trace).contains("better-code"));
    assert!(error(&mut w, &format!("base: nothing\n{ONE}")).contains("nothing"));
    git(&w.core, "api", &["checkout", "-q", "--detach"]);
    assert!(error(&mut w, ONE).contains("no branch is checked out"));
    assert_eq!(w.c.snapshot().plans, []);
}

/// TestEngineResubmitReplacesUnstarted of the Go version.
#[test]
fn a_plan_that_has_not_started_is_replaced() {
    let mut w = Work::new();
    let plan = w.submit(ONE);
    assert_eq!((plan.id.as_str(), plan.status), ("orders", PlanStatus::Draft));
    let again = w.submit("name: orders\ntitle: Other\nstages: [{id: page, prompt: do it}]\n");
    assert_eq!((again.id.as_str(), again.stages[0].id.as_str()), ("orders", "page"));
    assert_eq!(w.c.snapshot().plans.len(), 1);
    // The user went on in the meantime.
    git(&w.core, "api", &["commit", "-q", "--allow-empty", "-m", "second"]);
    git(&w.core, "api", &["checkout", "-qb", "other"]);
    w.c.ok(w.start_again());
    let plan = w.wait(|plan| plan.status == PlanStatus::Running);
    let head = git(&w.core, "api", &["rev-parse", "HEAD"]);
    assert_eq!((plan.repos[0].base.as_ref(), plan.repos[0].target.as_deref()), (Some(&head), Some("other")));
    assert!(w.c.error(w.start_again()).contains("already"), "only once");
    // This one has a name of its own.
    let third = w.submit(ONE);
    assert_eq!(third.id, "orders-2");
}

#[test]
fn a_plan_does_not_take_the_branches_of_others() {
    let mut w = Work::new();
    git(&w.core, "api", &["branch", "wip/orders-endpoint"]);
    assert_eq!(w.submit(ONE).id, "orders-2");
    let pr = "finish: [commit, merge, pr]\nmerge: {branch: feat/x}\n";
    git(&w.core, "api", &["branch", "feat/x/y"]);
    let error = w.check(&format!("{ONE}{pr}")).unwrap_err();
    assert!(error.contains("feat/x"), "{error}");
}

/// TestSourceDirSurvivesResubmitAndDelete of the Go version.
#[test]
fn the_files_of_a_plan_are_ours() {
    let mut w = Work::new();
    w.c.ok(w.put("orders", "plan.yml", &ONE.replace("prompt: do it", "prompt_file: endpoint.md")));
    let submit =
        Request::SubmitPlan { origin: w.origin(), source: PlanSource::Saved("orders".into()), start: false };
    assert!(w.c.error(submit.clone()).contains("endpoint.md"));
    w.c.ok(w.put("orders", "endpoint.md", "do the endpoint"));
    let plan = w.plan_reply(submit.clone());
    assert_eq!(plan.spec.stages[0].prompt, "do the endpoint");
    w.plan_reply(submit);
    let files = Request::PlanFiles { origin: w.origin(), plan: "orders".into() };
    assert!(matches!(w.c.ask(files), Reply::Names(names) if names == ["plan.yml", "endpoint.md"]));
    assert!(w.c.error(w.put("orders", "../x", "x")).contains("name"));
    assert_eq!(git(&w.core, "api", &["status", "--porcelain"]), "", "nothing in the repository");
    assert!(matches!(w.c.ask(w.remove(false)), Reply::Cleaned(_)));
    assert!(matches!(w.file("orders", "plan.yml"), Reply::Error(_)));
}

/// TestEngineEditAndDelete of the Go version.
#[test]
fn a_stage_can_change_until_it_runs() {
    let mut w = Work::new();
    let plan = w.start(
        "
name: orders
finish: [commit]
stages:
  - {id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}
  - {id: page, prompt: do the page, depends_on: [endpoint], commit: {message: 'feat: page'}}
",
    );
    let edit = |w: &Work, stage: StageSpec| Request::EditStage {
        origin: w.origin(),
        plan: w.plan.clone(),
        stage: Box::new(stage),
    };
    w.worker("endpoint", "implement");
    let first = plan.spec.stages[0].clone();
    assert!(w.c.error(edit(&w, first)).contains("running"));
    let page = StageSpec {
        prompt: "do the page well".into(),
        folders: vec!["web".into()],
        ..plan.spec.stages[1].clone()
    };
    let plan = w.plan_reply(edit(&w, page));
    assert_eq!(plan.repos.len(), 2, "it changes another repository now");
    assert!(w.c.error(w.remove(true)).contains("cancel it first"));
    let project = Request::DeleteProject { project: w.project.id };
    w.c.error(project.clone());
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let agent = w.worker("page", "implement");
    assert_eq!(agent.cwd, w.tree("page", "web"));
    assert!(w.brief(&agent).contains("do the page well"));
    w.change("page", &[("web/new.txt", "new\n")]);
    w.finishes(&agent, "did it");
    w.is_done();
    assert_eq!(w.log("web", "wip/orders-page"), ["feat: page", "first"]);
    assert!(matches!(w.c.ask(w.remove(true)), Reply::Cleaned(cleaned) if cleaned.lost.len() == 2));
    w.no_traces();
    w.c.ok(project);
}

#[test]
fn an_agent_does_not_decide_about_plans() {
    let mut w = Work::new();
    w.start(ONE);
    let agent = w.worker("endpoint", "implement");
    let by = Work::by(&agent);
    let start = Request::StartPlan { origin: by.clone(), plan: w.plan.clone() };
    let submit = Request::SubmitPlan { origin: by, source: Work::source(ONE), start: false };
    assert!(w.c.error(start).contains("agents cannot"));
    assert!(w.c.error(submit).contains("agents cannot"));
}
