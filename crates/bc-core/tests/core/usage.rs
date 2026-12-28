use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::{Value, json};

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
        notify: false,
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
    // Only POST is for the receiver.
    let rest = endpoint.trim_start_matches("http://");
    let mut stream = TcpStream::connect(rest.split('/').next().unwrap()).unwrap();
    let path = rest.split_once('/').unwrap().1;
    write!(stream, "GET /{path}/v1/metrics HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 405"), "{answer:?}");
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

/// A Claude session that says where it reports and which run it is, and stays
/// until the test ends.
fn live_claude(core: &Core, c: &mut Client) -> (Session, String, u64) {
    let script = "#!/bin/sh\necho \"$BC_RUN\" > \"$BC_HOME/runs\"\n\
        echo \"${OTEL_EXPORTER_OTLP_ENDPOINT:-none}\" > \"$BC_HOME/endpoint\"\n\
        echo \"${OTEL_RESOURCE_ATTRIBUTES:-none}\" > \"$BC_HOME/attrs\"\n\
        printf '\\033[?2004hready\\n'\nexec cat\n";
    std::fs::write(core.path("bin/claude"), script).unwrap();
    let session = c.start(directory(core.path("api")), SessionKind::Claude, &[]);
    let run = core.read("runs").parse().unwrap();
    (session, core.read("endpoint"), run)
}

fn cost_body(session: &str, run: u64, dollars: f64, cumulative: bool) -> String {
    json!({"resourceMetrics": [{
        "resource": {"attributes": [
            {"key": "bc.session_id", "value": {"stringValue": session}},
            {"key": "bc.run", "value": {"stringValue": run.to_string()}}
        ]},
        "scopeMetrics": [{"metrics": [{
            "name": "claude_code.cost.usage",
            "sum": {"aggregationTemporality": if cumulative { 2 } else { 1 }, "isMonotonic": true,
                "dataPoints": [{"asDouble": dollars, "attributes": [{"key": "model", "value": {"stringValue": "claude-x"}}]}]}
        }]}]}]
    })
    .to_string()
}

fn input_body(session: &str, run: u64, tokens: u64) -> String {
    json!({"resourceMetrics": [{
        "resource": {"attributes": [
            {"key": "bc.session_id", "value": {"stringValue": session}},
            {"key": "bc.run", "value": {"stringValue": run.to_string()}}
        ]},
        "scopeMetrics": [{"metrics": [{
            "name": "claude_code.token.usage",
            "sum": {"aggregationTemporality": 1, "isMonotonic": true, "dataPoints": [{
                "asInt": tokens.to_string(),
                "attributes": [{"key": "type", "value": {"stringValue": "input"}}]
            }]}
        }]}]}]
    })
    .to_string()
}

fn status(c: &mut Client, session: &str, run: u64, dollars: f64) {
    let payload = json!({"cost": {"total_cost_usd": dollars}});
    c.ok(Request::StatusLine { session: session.into(), run: Some(run), payload });
}

fn session_cost(c: &mut Client, session: &str) -> Option<Usd> {
    c.snapshot().sessions.iter().find(|s| s.id == session).and_then(|s| s.usage.cost)
}

#[test]
fn telemetry_that_comes_after_a_status_line_replaces_it_everywhere() {
    let mut core = Core::new();
    core.project();
    let mut c = core.connect();
    let (session, endpoint, run) = live_claude(&core, &mut c);
    status(&mut c, &session.id, run, 0.3);
    assert_eq!(session_cost(&mut c, &session.id), Some(Usd(300_000_000)));
    assert_eq!(
        post(&endpoint, "/v1/metrics", &cost_body(&session.id, run, 0.5, true), false),
        "HTTP/1.1 200 OK"
    );
    until(&mut c, UsageBy::Session, |r| r.total.cost == Some(Usd(500_000_000)));
    // The live figure is the store's, not the store's plus what was replaced.
    assert_eq!(session_cost(&mut c, &session.id), Some(Usd(500_000_000)));
    // Tokens alone never erase a known cost.
    assert_eq!(post(&endpoint, "/v1/metrics", &input_body(&session.id, run, 100), false), "HTTP/1.1 200 OK");
    let shown = until(&mut c, UsageBy::Session, |r| r.total.tokens.is_some());
    assert_eq!(shown.total.cost, Some(Usd(500_000_000)));
    // Status lines of a run that telemetry already prices add nothing.
    status(&mut c, &session.id, run, 0.9);
    assert_eq!(session_cost(&mut c, &session.id), Some(Usd(500_000_000)));
    drop(c);
    core.restart();
    let total = report(&mut core.connect(), UsageBy::Session).total;
    assert_eq!(total.cost, Some(Usd(500_000_000)));
}

#[test]
fn a_status_line_after_telemetry_of_its_run_is_not_counted_twice() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let (session, endpoint, run) = live_claude(&core, &mut c);
    assert_eq!(
        post(&endpoint, "/v1/metrics", &cost_body(&session.id, run, 0.5, false), false),
        "HTTP/1.1 200 OK"
    );
    until(&mut c, UsageBy::Session, |r| r.total.cost.is_some());
    status(&mut c, &session.id, run, 0.9);
    assert_eq!(session_cost(&mut c, &session.id), Some(Usd(500_000_000)));
    assert_eq!(report(&mut c, UsageBy::Session).total.cost, Some(Usd(500_000_000)));
}

#[test]
fn a_run_stopped_by_a_restart_is_counted_once_and_not_twice_after_more_restarts() {
    let mut core = Core::new();
    core.project();
    let mut c = core.connect();
    let spec = core.script("slow", "cat > /dev/null; wait_for never");
    c.ok(Request::SetBackend { name: "slow".into(), spec: Some(spec) });
    let agent = c.agent(Request::StartAgent(StartAgent {
        origin: Origin { directory: core.path("api"), ..Origin::default() },
        role: "implement".into(),
        brief: "wait".into(),
        files: vec![],
        choice: AgentChoice { backend: Some("slow".into()), ..AgentChoice::default() },
        notify: false,
    }));
    c.wait(|s| s.agent(&agent.id).is_some_and(|a| a.active()));
    drop(c);
    core.restart();
    let mut c = core.connect();
    let stopped = c.snapshot().agent(&agent.id).cloned().unwrap();
    assert_eq!(stopped.status, AgentStatus::Interrupted);
    assert_eq!((stopped.usage.cost, stopped.usage.unknown), (None, 1));
    let total = report(&mut c, UsageBy::Day).total;
    assert_eq!((total.cost, total.unknown), (None, 1), "one run, one row");
    drop(c);
    core.restart();
    let mut c = core.connect();
    let total = report(&mut c, UsageBy::Day).total;
    assert_eq!((total.cost, total.unknown), (None, 1), "a second restart counts nothing again");
    assert_eq!(c.snapshot().agent(&agent.id).unwrap().usage.unknown, 1);
}

#[test]
fn removing_sessions_and_agents_keeps_their_money() {
    let mut core = Core::new();
    core.project();
    let mut c = core.connect();
    core.script("headless", PRICED);
    agent_run(&core, &mut c, None);
    let (session, endpoint, run) = live_claude(&core, &mut c);
    assert_eq!(
        post(&endpoint, "/v1/metrics", &cost_body(&session.id, run, 0.5, false), false),
        "HTTP/1.1 200 OK"
    );
    let of_session = |r: &UsageReport| {
        r.rows.iter().any(|row| {
            row.key.as_deref() == Some(session.id.as_str()) && row.usage.cost == Some(Usd(500_000_000))
        })
    };
    until(&mut c, UsageBy::Session, of_session);
    c.ok(Request::Kill { session: session.id.clone() });
    c.wait(|s| s.session(&session.id).is_some_and(|x| !x.running()));
    c.ok(Request::RemoveSession { session: session.id.clone() });
    let agent_id = c.snapshot().agents[0].id.clone();
    c.ok(Request::RemoveAgent { agent: agent_id });
    assert!(c.snapshot().sessions.iter().all(|s| s.id != session.id), "the session is gone");
    assert!(c.snapshot().agents.is_empty(), "the agent is gone");
    let total = report(&mut c, UsageBy::Day).total;
    assert_eq!(total.cost, Some(Usd(750_000_000)), "0.25 of the agent and 0.5 of the session");
    drop(c);
    core.restart();
    assert_eq!(
        report(&mut core.connect(), UsageBy::Day).total.cost,
        Some(Usd(750_000_000)),
        "restored from the store"
    );
}

fn log_body(session: &str, run: u64, records: &str) -> String {
    json!({"resourceLogs": [{
        "resource": {"attributes": [
            {"key": "bc.session_id", "value": {"stringValue": session}},
            {"key": "bc.run", "value": {"stringValue": run.to_string()}}
        ]},
        "scopeLogs": [{"logRecords": serde_json::from_str::<Value>(records).unwrap()}]
    }]})
    .to_string()
}

#[test]
fn decisions_and_errors_of_claude_go_to_the_activity_log_and_the_rest_does_not() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    let (session, endpoint, run) = live_claude(&core, &mut c);
    let records = r#"[
        {"attributes": [{"key": "event.name", "value": {"stringValue": "tool_decision"}},
            {"key": "tool_name", "value": {"stringValue": "Bash"}},
            {"key": "decision", "value": {"stringValue": "reject"}},
            {"key": "source", "value": {"stringValue": "user_reject"}}]},
        {"attributes": [{"key": "event.name", "value": {"stringValue": "tool_decision"}},
            {"key": "tool_name", "value": {"stringValue": "Read"}},
            {"key": "decision", "value": {"stringValue": "accept"}},
            {"key": "source", "value": {"stringValue": "config"}}]},
        {"attributes": [{"key": "event.name", "value": {"stringValue": "api_error"}},
            {"key": "error", "value": {"stringValue": "rate limited"}},
            {"key": "status_code", "value": {"stringValue": "429"}}]},
        {"attributes": [{"key": "event.name", "value": {"stringValue": "user_prompt"}}]}
    ]"#;
    assert_eq!(post(&endpoint, "/v1/logs", &log_body(&session.id, run, records), false), "HTTP/1.1 200 OK");
    let store = bc_store::Store::open(&core.path("bc.db")).unwrap();
    let end = Instant::now() + WAIT;
    let kinds = loop {
        let kinds: Vec<_> = store
            .events(None, None, 500)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind.starts_with("claude."))
            .map(|e| (e.kind, e.data))
            .collect();
        if kinds.len() >= 2 || Instant::now() > end {
            break kinds;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let kinds: Vec<_> = kinds.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(kinds, ["claude.api_error", "claude.tool_decision"], "the accepted config one is not news");
}

#[test]
fn a_users_telemetry_in_claude_settings_is_left_alone() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    std::fs::write(core.path("claude/settings.json"), r#"{"env": {"OTEL_METRICS_EXPORTER": "console"}}"#)
        .unwrap();
    let (_, endpoint, _) = live_claude(&core, &mut c);
    assert_eq!(endpoint, "none", "the session gets no endpoint of ours");
    assert_eq!(core.read("attrs"), "none");
}

#[test]
fn a_users_telemetry_in_a_project_settings_file_is_left_alone() {
    let core = Core::new();
    core.project();
    let mut c = core.connect();
    std::fs::create_dir_all(core.path("api/.claude")).unwrap();
    std::fs::write(
        core.path("api/.claude/settings.local.json"),
        r#"{"env": {"CLAUDE_CODE_ENABLE_TELEMETRY": "0"}}"#,
    )
    .unwrap();
    let (_, endpoint, _) = live_claude(&core, &mut c);
    assert_eq!(endpoint, "none");
    assert_eq!(core.read("attrs"), "none");
}

fn git_in(core: &Core, repo: &str, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(core.path(repo))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn what_a_flow_with_a_task_uses_is_counted_for_the_task() {
    let core = Core::new();
    for repo in ["api", "web"] {
        git_in(&core, repo, &["init", "-q", "-b", "main"]);
        for (name, value) in [("user.name", "Ana"), ("user.email", "ana@example.com")] {
            git_in(&core, repo, &["config", name, value]);
        }
        std::fs::write(core.path(repo).join("old.txt"), "one\n").unwrap();
        git_in(&core, repo, &["add", "-A"]);
        git_in(&core, repo, &["commit", "-qm", "first"]);
    }
    let project = core.project();
    let mut c = core.connect();
    // No checks: the flow's work is only what the session does.
    let config = ProjectConfig { checks: vec![], ..project.config.clone() };
    c.project(Request::SetConfig { origin: user(), project: project.id, config });
    let (session, endpoint, run) = live_claude(&core, &mut c);
    let Reply::Task(_) =
        c.ask(Request::AddTask { project: project.id, text: "fix the thing".into(), session: None })
    else {
        panic!("no task")
    };
    let started = c.ask(Request::StartFlow { session: session.id.clone(), start: FlowStart::Next });
    assert!(matches!(started, Reply::Flow(_)), "{started:?}");
    assert_eq!(
        post(&endpoint, "/v1/metrics", &cost_body(&session.id, run, 0.5, false), false),
        "HTTP/1.1 200 OK"
    );
    let shown = until(&mut c, UsageBy::Task, |r| r.rows.iter().any(|row| row.label == "fix the thing"));
    let row = shown.rows.iter().find(|row| row.label == "fix the thing").unwrap();
    assert_eq!((row.key.is_some(), row.usage.cost), (true, Some(Usd(500_000_000))));
}
