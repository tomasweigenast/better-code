//! What a restart of the running core does, read from its state. A core of
//! another protocol may not parse as ours, so only a few fields are read, from
//! raw JSON, and a missing one is no reason to fail.

use anyhow::Result;
use bc_proto::{PROTOCOL, Request, receive, send};
use serde_json::Value;

use crate::Client;

/// The core that runs, with its state as far as it can be read.
#[derive(Clone, Debug)]
pub struct Running {
    pub version: String,
    pub protocol: u32,
    /// None when the state could not be read.
    pub state: Option<Value>,
}

impl Running {
    /// The same protocol: the app can talk to it.
    pub fn same_protocol(&self) -> bool {
        self.protocol == PROTOCOL
    }
}

/// Reads the running core, of whatever version. Fails if none runs.
pub fn running() -> Result<Running> {
    let mut client = Client::connect_any()?;
    let hello = client.core().clone();
    let state = client.raw_snapshot().ok();
    Ok(Running { version: hello.version, protocol: hello.protocol, state })
}

/// What a restart of the core takes away, and what comes back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Impact {
    /// Claude sessions that run now: they come back, with their conversation.
    pub claude: Vec<String>,
    /// Shells that run now: they end and are not run again.
    pub shells: Vec<String>,
    /// Agents that work now: their work is interrupted.
    pub agents: usize,
    /// Stages of plans that run now: they are marked as interrupted.
    pub stages: usize,
    /// False if the state could not be read: then nothing is listed.
    pub readable: bool,
}

impl Impact {
    /// Whether something may be lost, and so the user must agree first. What
    /// is unknown may be lost.
    pub fn loses_work(&self) -> bool {
        !self.readable || !self.shells.is_empty() || self.agents > 0 || self.stages > 0
    }
}

/// Reads what runs from a raw state. Every field is optional.
pub fn impact(state: Option<&Value>) -> Impact {
    let Some(state) = state.filter(|s| s.is_object()) else { return Impact::default() };
    let list = |key: &str| state.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let text = |v: &Value, key: &str| {
        v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let mut out = Impact { readable: true, ..Impact::default() };
    for session in list("sessions") {
        if session.get("status").and_then(Value::as_str) != Some("running") {
            continue;
        }
        let label = text(session, "name")
            .or_else(|| text(session, "title"))
            .or_else(|| session.get("id").map(|id| format!("session {id}")))
            .unwrap_or_else(|| "a session".into());
        match session.get("kind").and_then(Value::as_str) {
            Some("claude") => out.claude.push(label),
            _ => out.shells.push(label),
        }
    }
    out.agents = list("agents")
        .iter()
        .filter(|a| {
            let status = a.get("status");
            status.and_then(Value::as_str) == Some("running")
                || status.is_some_and(|s| s.get("stalled").is_some())
        })
        .count();
    out.stages = list("plans")
        .iter()
        .flat_map(|plan| plan.get("stages").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default())
        .filter(|stage| stage.get("status").and_then(Value::as_str) == Some("running"))
        .count();
    out
}

impl Client {
    /// The state as the core sends it, unparsed.
    pub fn raw_snapshot(&mut self) -> Result<Value> {
        send(self.stream_mut(), &Request::Snapshot)?;
        let reply: Value =
            receive(self.stream_mut())?.ok_or_else(|| anyhow::anyhow!("the core closed the connection"))?;
        snapshot_of(reply)
    }
}

/// The state inside a reply to a snapshot request: `{"reply":"snapshot","data":…}`.
/// An error reply is an error here, so nothing is taken for an empty state.
fn snapshot_of(reply: Value) -> Result<Value> {
    match reply.get("reply").and_then(Value::as_str) {
        Some("snapshot") => {
            reply.get("data").cloned().ok_or_else(|| anyhow::anyhow!("the core sent a snapshot without data"))
        }
        Some("error") => {
            let why = reply.get("data").and_then(Value::as_str).unwrap_or("the core refused the snapshot");
            anyhow::bail!("{why}")
        }
        _ => Ok(reply),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lists_what_runs_and_tolerates_missing_fields() {
        let state = json!({
            "sessions": [
                { "id": 1, "kind": "claude", "status": "running", "name": "api" },
                { "id": 2, "kind": "shell", "status": "running" },
                { "id": 3, "kind": "claude", "status": { "ended": { "code": 0 } }, "title": "old" },
                { "id": 4, "kind": "claude", "status": "running", "title": "from title" },
                { "id": 5 }
            ],
            "agents": [
                { "status": "running" },
                { "status": { "stalled": { "reason": "x", "detail": "" } } },
                { "status": "done" }
            ],
            "plans": [ { "stages": [ { "status": "running" }, { "status": "pending" } ] }, { "other": 1 } ]
        });
        let got = impact(Some(&state));
        assert_eq!(got.claude, ["api", "from title"]);
        assert_eq!(got.shells, ["session 2"]);
        assert_eq!(got.agents, 2);
        assert_eq!(got.stages, 1);
        assert!(got.readable && got.loses_work());
    }

    #[test]
    fn nothing_readable_lists_nothing() {
        assert_eq!(impact(None), Impact::default());
        assert!(!impact(Some(&json!("odd"))).readable);
        assert!(impact(None).loses_work());
        let quiet = impact(Some(&json!({ "sessions": [{ "kind": "claude", "status": "running" }] })));
        assert_eq!(quiet.claude, ["a session"]);
        assert!(!quiet.loses_work());
    }

    #[test]
    fn a_snapshot_reply_gives_its_data_and_an_error_gives_none() {
        let reply = json!({"reply": "snapshot", "data": {"sessions": [{"status": "running"}]}});
        assert_eq!(snapshot_of(reply).unwrap()["sessions"][0]["status"], "running");
        let error = json!({"reply": "error", "data": "boom"});
        assert_eq!(snapshot_of(error).unwrap_err().to_string(), "boom");
    }
}
