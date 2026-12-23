//! What a plan costs: what its agents and its sessions used, and that the
//! money stays when they are removed.

use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::time::Instant;

use serde_json::json;

use super::*;

/// An agent that prices its work and ends when the test says so.
const PRICED_AGENT: &str = r#"cat > "$BC_HOME/brief-$BC_AGENT_ID"; echo >> "$BC_HOME/brief-$BC_AGENT_ID"
wait_for "go-$BC_AGENT_ID"
printf '%s\n' '{"type":"result","result":"done","total_cost_usd":0.25,"usage":{"input_tokens":1,"output_tokens":1}}'"#;

/// Claude Code, interactively: it says where to report and which run it is,
/// then it keeps what is typed.
const SESSION: &str = "#!/bin/sh
if [ \"$1\" = -p ]; then
  export BC_HOME=\"${BC_HOME-${0%/bin/claude}}\"
  exec sh \"$BC_HOME/bin/headless\" \"$@\"
fi
echo \"$BC_RUN\" >> \"$BC_HOME/runs\"
echo \"${OTEL_EXPORTER_OTLP_ENDPOINT:-none}\" > \"$BC_HOME/endpoint\"
printf '\\033[?2004hready\\n'
exec tee \"$BC_HOME/input\"
";

fn post(endpoint: &str, body: &str) -> String {
    let rest = endpoint.trim_start_matches("http://");
    let (host, token) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    let request = format!(
        "POST /{token}/v1/metrics HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut stream, &mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

fn delta(session: &str, run: &str, dollars: f64) -> String {
    json!({"resourceMetrics": [{
        "resource": {"attributes": [
            {"key": "bc.session_id", "value": {"stringValue": session}},
            {"key": "bc.run", "value": {"stringValue": run}}
        ]},
        "scopeMetrics": [{"metrics": [{
            "name": "claude_code.cost.usage",
            "sum": {"aggregationTemporality": 1, "isMonotonic": true,
                "dataPoints": [{"asDouble": dollars, "attributes": [{"key": "model", "value": {"stringValue": "claude-x"}}]}]}
        }]}]}]
    })
    .to_string()
}

/// What the user types into the session is there, and it submits it.
#[track_caller]
fn receives(w: &mut Work, session: &Session, text: &str) {
    let end = Instant::now() + WAIT;
    loop {
        let input = fs::read(w.core.path("input")).unwrap_or_default();
        if String::from_utf8_lossy(&input).contains(text) {
            break;
        }
        assert!(Instant::now() < end, "no {text:?} typed");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    w.c.hook(&session.id, "UserPromptSubmit", json!({"prompt": text}));
}

/// The session says its turn is over.
fn ends_turn(w: &mut Work, session: &Session, summary: &str) {
    let origin = Origin { session: Some(session.id.clone()), ..Origin::default() };
    w.is_ready(origin, summary);
    w.c.hook(&session.id, "Stop", json!({"last_assistant_message": summary}));
}

/// The session of a stage, once it is there and ready.
#[track_caller]
fn session_of(w: &mut Work, stage: &str) -> Session {
    let of = PlanRef::stage(&w.plan, stage);
    let is_it = |s: &&Session| s.plan.as_ref() == Some(&of) && s.running();
    let session = w.until(|s| s.sessions.iter().find(is_it).cloned());
    w.c.wait_text(&session.id, "ready");
    w.c.hook(&session.id, "SessionStart", json!({"source": "startup"}));
    session
}

fn money(w: &mut Work, by: UsageBy) -> UsageReport {
    match w.c.ask(Request::Usage { filter: UsageFilter::default(), by }) {
        Reply::Usage(report) => report,
        other => panic!("{other:?}"),
    }
}

fn plan_row(report: &UsageReport, plan: &str) -> Option<Usd> {
    report.rows.iter().find(|row| row.key.as_deref() == Some(plan)).and_then(|row| row.usage.cost)
}

#[test]
fn a_plan_costs_what_its_agents_and_sessions_used_and_keeps_it_when_removed() {
    let mut w = Work::new();
    w.core.script("headless", PRICED_AGENT);
    fs::write(w.core.path("bin/claude"), SESSION).unwrap();
    // The memory is not part of this plan's money.
    let changed = w.c.ask(Request::ChangeSettings {
        origin: Origin::default(),
        changes: json!({"memory": {"enabled": false}}),
    });
    assert!(matches!(changed, Reply::Settings(_)), "{changed:?}");
    w.start(
        "name: orders
defaults: {executor: session, checks: [tests]}
finish: [commit]
stages:
  - id: one
    prompt: do one
    commit: {message: 'feat: one'}
",
    );
    let session = session_of(&mut w, "one");
    receives(&mut w, &session, "do one");
    // The session's telemetry: half a dollar, as a delta, while it runs.
    let endpoint = w.core.read("endpoint");
    let run = w.core.read("runs").lines().last().unwrap().to_owned();
    assert_eq!(post(&endpoint, &delta(&session.id, &run, 0.5)), "HTTP/1.1 200 OK");
    w.change("one", &[("api/new.txt", "new\n")]);
    ends_turn(&mut w, &session, "did one");
    // The checks run an agent that prices a quarter of a dollar.
    w.checks("one", "tests", true);
    let plan = w.is_done();

    let snapshot = w.c.snapshot();
    let of_plan = |p: &Option<PlanRef>| p.as_ref().is_some_and(|p| p.plan == plan.id);
    let agents: Usd = snapshot.agents.iter().filter(|a| of_plan(&a.plan)).filter_map(|a| a.usage.cost).sum();
    let sessions: Usd =
        snapshot.sessions.iter().filter(|s| of_plan(&s.plan)).filter_map(|s| s.usage.cost).sum();
    // Each agent of the plan priced a quarter of a dollar: the checks, and the
    // commit message if an agent writes it.
    let count = snapshot.agents.iter().filter(|a| of_plan(&a.plan)).count() as i64;
    assert!(count >= 1, "{:?}", snapshot.agents);
    assert_eq!((agents, sessions), (Usd(250_000_000 * count), Usd(500_000_000)));
    let shown = money(&mut w, UsageBy::Plan);
    let expected = Usd(250_000_000 * count + 500_000_000);
    assert_eq!(plan_row(&shown, &plan.id), Some(expected), "the plan is the sum of its parts");

    // Removing what the plan used keeps its money.
    if w.c.snapshot().session(&session.id).is_some_and(|s| s.running()) {
        w.c.ok(Request::Kill { session: session.id.clone() });
        w.c.wait(|s| s.session(&session.id).is_some_and(|x| !x.running()));
    }
    w.c.ok(Request::RemoveSession { session: session.id.clone() });
    let agent = w.c.snapshot().agents.iter().find(|a| of_plan(&a.plan)).map(|a| a.id.clone()).unwrap();
    w.c.ok(Request::RemoveAgent { agent });
    let removed = w.c.ask(w.remove(true));
    assert!(matches!(removed, Reply::Cleaned(_)), "{removed:?}");
    // The plan's id goes with the plan (the usage keeps its money under no plan).
    let kept = money(&mut w, UsageBy::Plan);
    assert_eq!(kept.rows.iter().find(|r| r.key.is_none()).and_then(|r| r.usage.cost), Some(expected));
    let total = money(&mut w, UsageBy::Day).total;
    assert_eq!(total.cost, Some(expected));
}
