use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::json;

use crate::harness::{Client, Core, WAIT};

fn directory(path: PathBuf) -> Place {
    Place::Directory(path)
}

fn user() -> Origin {
    Origin::default()
}

fn everything() -> UsageFilter {
    UsageFilter { project: None, plan: None, since: None, until: None }
}

fn report(c: &mut Client, by: UsageBy) -> UsageReport {
    match c.ask(Request::Usage { filter: everything(), by }) {
        Reply::Usage(report) => report,
        other => panic!("{other:?}"),
    }
}

/// Polls the report until it says what `done` wants, as exports arrive later.
fn until(c: &mut Client, by: UsageBy, done: impl Fn(&UsageReport) -> bool) -> UsageReport {
    let end = Instant::now() + WAIT;
    loop {
        let report = report(c, by);
        if done(&report) {
            return report;
        }
        assert!(Instant::now() < end, "{report:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

const PRICED: &str = r#"cat > /dev/null; printf '%s\n' '{"type":"result","result":"ok","total_cost_usd":0.25,"usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":3,"cache_creation_input_tokens":2}}'"#;

fn agent_run(core: &Core, c: &mut Client, backend: Option<&str>) {
    let request = StartAgent {
        origin: Origin { directory: core.path("api"), ..Origin::default() },
        role: "implement".into(),
        brief: "do it".into(),
        files: vec![],
        choice: AgentChoice { backend: backend.map(str::to_owned), ..AgentChoice::default() },
    };
    let agent = c.agent(Request::StartAgent(request));
    let end = Instant::now() + WAIT;
    loop {
        let snapshot = c.snapshot();
        if snapshot.agents.iter().any(|a| a.id == agent.id && a.status == AgentStatus::Done) {
            return;
        }
        assert!(Instant::now() < end, "the agent did not end");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_run_that_says_what_it_cost_is_counted_and_kept_across_a_restart() {
    let mut core = Core::new();
    let project = core.project();
    let mut c = core.connect();
    // Claude Code is the default backend, and its headless run is this script.
    core.script("headless", PRICED);
    agent_run(&core, &mut c, None);
    let total = report(&mut c, UsageBy::Plan).total;
    assert_eq!(total.cost, Some(Usd(250_000_000)));
    assert_eq!(total.unknown, 0);
    let tokens = total.tokens.unwrap();
    assert_eq!((tokens.input, tokens.output, tokens.cache_read, tokens.cache_write), (10, 5, 3, 2));
    // By project, the same money.
    let by_project = report(&mut c, UsageBy::Project);
    assert_eq!(by_project.rows.iter().map(|r| r.usage.cost).sum::<Option<Usd>>(), Some(Usd(250_000_000)));
    assert_eq!(by_project.rows[0].label, project.name);
    drop(c);
    core.restart();
    let total = report(&mut core.connect(), UsageBy::Day).total;
    assert_eq!(total.cost, Some(Usd(250_000_000)), "the sums are restored from the store");
}

#[test]
fn a_run_that_does_not_say_its_cost_is_unknown_not_free() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    core.script("headless", "cat > /dev/null; answer fine");
    agent_run(&core, &mut c, None);
    let total = report(&mut c, UsageBy::Day).total;
    assert_eq!(total.cost, None);
    assert_eq!(total.unknown, 1);
}

/// Posts a body the way an OTLP exporter does, and returns the status line.
fn post(endpoint: &str, path: &str, body: &str, chunked: bool) -> String {
    let rest = endpoint.trim_start_matches("http://");
    let mut stream = TcpStream::connect(rest.split('/').next().unwrap()).unwrap();
    let head = format!(
        "POST /{}{path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n",
        rest.split_once('/').unwrap().1
    );
    let payload = if chunked {
        format!(
            "Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            body.len()
        )
    } else {
        format!("Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    };
    stream.write_all(format!("{head}{payload}").as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_owned()
}

fn cost_metric(session: &str, dollars: f64) -> String {
    json!({"resourceMetrics": [{
        "resource": {"attributes": [{"key": "bc.session_id", "value": {"stringValue": session}}]},
        "scopeMetrics": [{"metrics": [{
            "name": "claude_code.cost.usage",
            "sum": {"aggregationTemporality": 2, "isMonotonic": true, "dataPoints": [{
                "asDouble": dollars,
                "attributes": [{"key": "model", "value": {"stringValue": "claude-x"}}]
            }]}}
        ]}]}]
    })
    .to_string()
}

#[test]
fn a_claude_session_reports_its_cost_through_the_core_even_after_it_ended() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    // The session says where to report, then ends.
    std::fs::write(
        core.path("bin/claude"),
        "#!/bin/sh\necho \"${OTEL_EXPORTER_OTLP_ENDPOINT:-none}\" > \"$BC_HOME/endpoint\"\n",
    )
    .unwrap();
    let session = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let endpoint = core.read("endpoint");
    assert!(endpoint.starts_with("http://127.0.0.1:"), "{endpoint}");
    // Chunked, the way some exporters send, and with a Content-Length.
    assert_eq!(post(&endpoint, "/v1/metrics", &cost_metric(&session.id, 0.5), true), "HTTP/1.1 200 OK");
    let report = until(&mut c, UsageBy::Session, |r| r.total.cost.is_some());
    assert_eq!(report.total.cost, Some(Usd(500_000_000)));
    assert_eq!(report.rows[0].key.as_deref(), Some(session.id.as_str()));
    // A cumulative total that grows counts only what is new.
    assert_eq!(post(&endpoint, "/v1/metrics", &cost_metric(&session.id, 0.75), false), "HTTP/1.1 200 OK");
    let report = until(&mut c, UsageBy::Session, |r| r.total.cost == Some(Usd(750_000_000)));
    assert_eq!(report.total.cost, Some(Usd(750_000_000)));
}

#[test]
fn the_receiver_refuses_what_is_not_for_it() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    std::fs::write(
        core.path("bin/claude"),
        "#!/bin/sh\necho \"${OTEL_EXPORTER_OTLP_ENDPOINT:-none}\" > \"$BC_HOME/endpoint\"\n",
    )
    .unwrap();
    c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let endpoint = core.read("endpoint");
    let (base, token) = endpoint.rsplit_once('/').unwrap();
    let wrong = format!("{base}/nope");
    assert_eq!(post(&wrong, "/v1/metrics", "{}", false), "HTTP/1.1 404 Not Found");
    assert_eq!(post(&endpoint, "/v1/metrics", "not json", false), "HTTP/1.1 400 Bad Request");
    assert!(token.len() >= 16);
}

#[test]
fn with_telemetry_off_a_claude_session_is_not_told_where_to_report() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    c.ask(Request::ChangeSettings { origin: user(), changes: json!({"telemetry": false}) });
    std::fs::write(
        core.path("bin/claude"),
        "#!/bin/sh\necho \"${OTEL_EXPORTER_OTLP_ENDPOINT:-none}\" > \"$BC_HOME/endpoint\"\n",
    )
    .unwrap();
    c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    assert_eq!(core.read("endpoint"), "none");
}

#[test]
fn a_report_with_no_money_is_empty() {
    let core = Core::new();
    let mut c = core.connect();
    let total = report(&mut c, UsageBy::Day).total;
    assert!(total.is_empty());
}
