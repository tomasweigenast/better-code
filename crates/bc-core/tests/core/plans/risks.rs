//! A risk that the user answered does not pass a tests check at the end of the
//! plan: the failure stands. A new risk stops it too.

use super::*;

const ONE: &str = "name: orders\ndefaults: {executor: headless, checks: [review]}\nfinish: [commit, merge, tests]\n\
    stages: [{id: endpoint, prompt: do the endpoint, commit: {message: 'feat: endpoint'}}]\n";

impl Work {
    /// A check ends with these risks, and a verdict that says so.
    #[track_caller]
    fn found(&mut self, stage: &str, role: &str, risks: &[&str]) {
        let agent = self.worker(stage, role);
        for risk in risks {
            self.note(&agent, NoteKind::Risk, risk);
        }
        self.note(&agent, NoteKind::ResultFail, "they are there");
        self.ends(&agent);
    }
}

/// A stage whose review found a risk, which the user approved.
fn approved_risk(w: &mut Work) {
    w.start(ONE);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    w.found("endpoint", "review", &["api/new.txt:1 the lock is held"]);
    let flow = w.approval("endpoint");
    assert!(flow.reason.as_deref().unwrap_or_default().contains("still find problems"));
    w.c.ok(Work::approve(&flow));
}

#[test]
fn a_new_risk_at_the_end_stops_it_next_to_the_approved_one() {
    let mut w = Work::new();
    w.config(|config| config.max_rounds = 0);
    approved_risk(&mut w);
    w.restart();

    w.found("end", "tests", &["api/new.txt:1 the lock is held", "api/other.txt:2 a new mistake"]);
    let flow = w.approval("end");
    let titles: Vec<_> =
        flow.checks.iter().flat_map(|check| check.findings.iter()).map(|n| n.title.clone()).collect();
    assert!(titles.iter().any(|title| title.contains("a new mistake")), "{titles:?}");
    assert!(flow.reason.as_deref().unwrap_or_default().contains("still find problems"));
}

/// A tests check never passes on a settled risk: its failure is not a
/// judgment that the user accepts.
#[test]
fn a_tests_check_does_not_pass_on_a_settled_risk() {
    let mut w = Work::new();
    w.config(|config| config.max_rounds = 0);
    approved_risk(&mut w);
    w.restart();

    w.found("end", "tests", &["API/new.txt:1: The lock is held!"]);
    w.approval("end");
}

/// The id of the risk that a fix message names.
#[track_caller]
fn risk_id(text: &str) -> String {
    let at = text.find("RISK R").expect("a risk with its id") + "RISK ".len();
    text[at..at + 7].to_owned()
}

/// Asks the fixing agent's question about a risk. `options` are the ones the
/// agent gives; the core adds the one that accepts the risk.
fn ask_about(w: &mut Work, agent: &Agent, id: &str, options: &[&str]) -> i64 {
    let choices = (!options.is_empty()).then(|| Choices {
        options: options.iter().map(|o| o.to_string()).collect(),
        recommended: 0,
        many: false,
    });
    let ask = Request::Ask {
        origin: Work::by(agent),
        text: "Is this right?".into(),
        choices,
        risks: Some(vec![id.into()]),
    };
    w.c.question(ask).id
}

/// A stage whose review found a risk, and the fixing agent that is asked about it.
fn fixing(w: &mut Work) -> (Agent, String) {
    w.config(|config| config.max_rounds = 1);
    w.start(ONE);
    w.does("endpoint", &[("api/new.txt", "new\n")]);
    w.found("endpoint", "review", &["api/new.txt:1 the lock is held"]);
    let fixer = w.worker("endpoint", "implement");
    let id = risk_id(&w.brief(&fixer));
    (fixer, id)
}

#[test]
fn accepting_a_risk_in_a_question_settles_it_even_when_reworded() {
    let mut w = Work::new();
    let (fixer, id) = fixing(&mut w);
    let question = ask_about(&mut w, &fixer, &id, &[]);
    w.c.ok(Request::Answer { question, answer: Answer::option(0) });
    w.finishes(&fixer, "fixed");
    // The reviewer words it again, and names the risk it accepted.
    let reworded = format!("{id} API/new.txt:1: The lock is held!");
    w.found("endpoint", "review", &[reworded.as_str()]);
    // Nothing is sent back to fix it: the checks pass.
    let flow = w.approval("endpoint");
    assert!(!flow.reason.unwrap_or_default().contains("still find problems"));
}

#[test]
fn another_option_in_a_question_about_a_risk_leaves_it_open() {
    let mut w = Work::new();
    let (fixer, id) = fixing(&mut w);
    let question = ask_about(&mut w, &fixer, &id, &["Fix it", "Not sure"]);
    w.c.ok(Request::Answer { question, answer: Answer::option(0) });
    w.finishes(&fixer, "fixed");

    w.found("endpoint", "review", &["API/new.txt:1: The lock is held!"]);
    let flow = w.approval("endpoint");
    assert!(flow.reason.unwrap_or_default().contains("still find problems"));
}

#[test]
fn a_reworded_risk_without_its_id_stops_the_flow_again() {
    let mut w = Work::new();
    let (fixer, id) = fixing(&mut w);
    let question = ask_about(&mut w, &fixer, &id, &[]);
    w.c.ok(Request::Answer { question, answer: Answer::option(0) });
    w.finishes(&fixer, "fixed");

    // Documented limit: a reviewer that words it differently and does not name the id.
    w.found("endpoint", "review", &["api/new.txt:1 the lock is taken"]);
    let flow = w.approval("endpoint");
    assert!(flow.reason.unwrap_or_default().contains("still find problems"));
}
