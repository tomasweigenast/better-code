//! What a review says about the acceptance criteria of a stage: a criterion
//! that it finds met is proven by it, one that it finds unmet is a risk, and
//! nobody else can say either.

use bc_domain::plan::{label, proof};

use super::*;

const CRITERIA: &str = "name: orders\ndefaults: {executor: headless, checks: [review]}\nfinish: [commit, merge, tests]\n\
    stages: [{id: endpoint, prompt: do the endpoint, criteria: [\"the endpoint lists the orders\", \"an unknown customer gets 404\"], commit: {message: 'feat: endpoint'}}]\n";

#[test]
fn the_review_is_told_the_criteria_and_how_to_answer_them() {
    let mut w = Work::new();
    w.start(CRITERIA);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let review = w.worker("endpoint", "review");
    let brief = w.brief(&review);
    assert!(brief.contains("1. the endpoint lists the orders"), "{brief}");
    assert!(brief.contains("2. an unknown customer gets 404"), "{brief}");
    assert!(brief.contains("bcode criterion <number> met"), "{brief}");
}

#[test]
fn a_review_that_finds_a_criterion_met_proves_it_and_only_that_one() {
    let mut w = Work::new();
    w.start(CRITERIA);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let review = w.worker("endpoint", "review");
    w.c.ok(Request::Criterion {
        origin: Work::by(&review),
        number: 1,
        met: true,
        basis: "api/new.txt returns the list".into(),
    });
    w.checks("endpoint", "review", true);
    // The review did not open the file, so the user is asked: the proof stays.
    w.approval("endpoint");
    let plan =
        w.wait(|plan| plan.stage("endpoint").is_some_and(|stage| proof(stage, 1) != Proof::Unverified));
    let stage = plan.stage("endpoint").unwrap();
    assert_eq!(proof(stage, 1), Proof::Reviewed { basis: "api/new.txt returns the list".into() });
    assert_eq!(label(&proof(stage, 2)), "unverified");
}

#[test]
fn the_checks_that_go_after_the_review_keep_what_it_said() {
    let mut w = Work::new();
    w.start(&CRITERIA.replace("checks: [review]", "checks: [review, tests]"));
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let review = w.worker("endpoint", "review");
    let (origin, basis) = (Work::by(&review), "api/new.txt returns the list".to_owned());
    w.c.ok(Request::Criterion { origin, number: 1, met: true, basis: basis.clone() });
    w.checks("endpoint", "review", true);
    let tests = w.worker("endpoint", "tests");
    let brief = w.brief(&tests);
    assert!(brief.contains("Don't run the whole suite"), "{brief}");
    let plan = w.wait(|plan| plan.stage("endpoint").is_some());
    assert_eq!(proof(plan.stage("endpoint").unwrap(), 1), Proof::Reviewed { basis });
}

#[test]
fn a_criterion_that_the_review_finds_unmet_is_a_risk_of_the_stage() {
    let mut w = Work::new();
    w.config(|config| config.max_rounds = 0);
    w.start(CRITERIA);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let review = w.worker("endpoint", "review");
    w.c.ok(Request::Criterion {
        origin: Work::by(&review),
        number: 2,
        met: false,
        basis: "an unknown customer returns 200".into(),
    });
    w.checks("endpoint", "review", true);
    let flow = w.approval("endpoint");
    let titles: Vec<_> =
        flow.checks.iter().flat_map(|c| c.findings.iter()).map(|n| n.title.clone()).collect();
    assert!(titles.iter().any(|t| t.contains("criterion 2 of endpoint is not met")), "{titles:?}");
}

#[test]
fn only_the_review_of_a_stage_can_say_whether_a_criterion_is_met() {
    let mut w = Work::new();
    w.start(CRITERIA);
    let implement = w.worker("endpoint", "implement");
    let reply = w.c.ask(Request::Criterion {
        origin: Work::by(&implement),
        number: 1,
        met: true,
        basis: "it works".into(),
    });
    assert!(matches!(&reply, Reply::Error(e) if e.contains("only the review")), "{reply:?}");
}

#[test]
fn a_number_that_the_stage_does_not_have_is_refused() {
    let mut w = Work::new();
    w.start(CRITERIA);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    let review = w.worker("endpoint", "review");
    let reply = w.c.ask(Request::Criterion {
        origin: Work::by(&review),
        number: 3,
        met: true,
        basis: "it works".into(),
    });
    assert!(matches!(&reply, Reply::Error(e) if e.contains("from 1 to 2")), "{reply:?}");
}

#[test]
fn the_criteria_of_a_plan_that_has_not_started_are_changed_at_once() {
    let mut w = Work::new();
    w.submit(CRITERIA);
    let change = |criteria: &[&str]| StageCriteria {
        stage: "endpoint".into(),
        criteria: criteria.iter().map(|c| c.to_string()).collect(),
    };
    let origin = w.origin();
    let request = |stages| Request::SetCriteria { origin: origin.clone(), plan: "orders".into(), stages };
    let reply = w.c.ask(request(vec![change(&["only this one"])]));
    let Reply::Plan(plan) = reply else { panic!("{reply:?}") };
    assert_eq!(plan.spec.stage("endpoint").unwrap().criteria, ["only this one"]);
    let reply = w.c.ask(request(vec![change(&[]), StageCriteria { stage: "nope".into(), criteria: vec![] }]));
    assert!(matches!(&reply, Reply::Error(e) if e.contains("there is no stage")), "{reply:?}");
    let plan = w.until(|s| s.plans.iter().find(|p| p.id == "orders").cloned());
    assert_eq!(plan.spec.stage("endpoint").unwrap().criteria, ["only this one"], "all or none");
}
