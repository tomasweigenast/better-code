//! A risk that the user answered does not stop the plan again, at the end of
//! it or in a stage that comes after. A new risk still does.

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
fn a_risk_the_user_approved_does_not_stop_the_end_of_the_plan() {
    let mut w = Work::new();
    w.config(|config| config.max_rounds = 0);
    approved_risk(&mut w);
    w.restart();

    // The end of the plan finds it again, written in other words.
    w.found("end", "tests", &["API/new.txt:1: The lock is held!"]);
    w.is_done();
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
