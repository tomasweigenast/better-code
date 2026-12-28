//! What the retention forgets, and what it keeps: the money always, the
//! agents of a plan that goes on, and the transcripts of those that ended.

use bc_proto::{Agent, AgentStatus, Entry, Usage, UsageBy, UsageFilter, Usd, What};
use serde_json::json;
use tempfile::TempDir;

use crate::{FolderSpec, Store};

fn store() -> (TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("bc.db")).unwrap();
    (dir, store)
}

fn agent(id: &str, plan: Option<&str>, ended_at: i64) -> Agent {
    Agent {
        id: id.into(),
        project: 1,
        session: None,
        plan: plan.map(|plan| bc_proto::PlanRef { plan: plan.into(), stage: Some("api".into()) }),
        role: "implement".into(),
        title: "work".into(),
        cwd: "/a".into(),
        backend: "claude".into(),
        model: None,
        effort: None,
        status: AgentStatus::Done,
        doing: None,
        used_model: None,
        usage: Usage::default(),
        started_at: 1,
        ended_at: Some(ended_at),
        stalled_at: None,
        background: vec![],
        waits: false,
        delegated: Default::default(),
    }
}

fn entries(store: &Store, id: &str) -> usize {
    store.entries(id, 0, 100).unwrap().len()
}

fn priced(dollars: i64) -> Usage {
    Usage { cost: Some(Usd(dollars)), tokens: None, unknown: 0 }
}

#[test]
fn forgetting_keeps_the_money_and_the_agents_of_plans_that_go_on() {
    let (_dir, s) = store();
    s.create_project("p", &[FolderSpec { path: "/a".into(), alias: None, repo: None }]).unwrap();
    s.add_plan("over", 1, "name: over", &json!({"plan": {"status": "done"}})).unwrap();
    s.add_plan("going", 1, "name: going", &json!({"plan": {"status": "running"}})).unwrap();
    let plain = agent("plain", None, 10);
    let over = agent("over-a", Some("over"), 10);
    let going = agent("going-a", Some("going"), 10);
    for a in [&plain, &over, &going] {
        s.add_agent(a, "brief").unwrap();
        let note = Entry { at: 1, what: What::Note { text: "said".into() } };
        s.add_entries(&a.id, 0, &[note]).unwrap();
        assert_eq!(entries(&s, &a.id), 1, "{} has its transcript", a.id);
    }
    // Their money, which is in the usage and not in the agents.
    for id in ["plain", "over-a", "going-a"] {
        s.end_agent(
            &agent(id, None, 10),
            None,
            &crate::NewUsage {
                source: crate::Source::Result,
                project: 1,
                session: None,
                run: None,
                agent: Some(id.into()),
                plan: None,
                stage: None,
                task: None,
                role: None,
                backend: "claude".into(),
                model: None,
                at: 10,
                version: "1.0.0".into(),
                usage: priced(1_000),
            },
        )
        .unwrap();
    }
    s.forget_agents(20).unwrap();
    // An agent that ended with no plan is forgotten, its money is not.
    assert!(s.agent("plain").unwrap().is_none());
    // A plan that is over keeps the agent, without its transcript.
    assert!(s.agent("over-a").unwrap().is_some());
    assert_eq!(entries(&s, "over-a"), 0);
    // A plan that goes on keeps everything.
    assert!(s.agent("going-a").unwrap().is_some());
    assert_eq!(entries(&s, "going-a"), 1);
    // Nothing of the money went.
    let total: Usage = s
        .usage_report(&UsageFilter::default(), UsageBy::Day)
        .unwrap()
        .into_iter()
        .map(|(_, usage)| usage)
        .fold(Usage::default(), |sum, usage| sum + usage);
    assert_eq!(total.cost, Some(Usd(3_000)));
}

#[test]
fn an_agent_that_is_not_ended_is_not_forgotten() {
    let (_dir, s) = store();
    s.create_project("p", &[FolderSpec { path: "/a".into(), alias: None, repo: None }]).unwrap();
    let mut running = agent("running", None, 10);
    running.status = AgentStatus::Running;
    running.ended_at = None;
    s.add_agent(&running, "brief").unwrap();
    s.forget_agents(i64::MAX).unwrap();
    assert!(s.agent("running").unwrap().is_some());
}
