//! Agents without a terminal, and the notes that all agents leave.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Entry, Millis, PlanRef, ProjectId, SessionId, Usage};

/// Short and stable, e.g. "k3f9". Never the id of a session.
pub type AgentId = String;
/// Shown as `n12`.
pub type NoteId = i64;

/// Some work that a headless agent does. Another agent may take it over
/// without changing its id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub id: AgentId,
    pub project: ProjectId,
    /// The session that asked for it.
    pub session: Option<SessionId>,
    /// The plan that it works for.
    #[serde(default)]
    pub plan: Option<PlanRef>,
    pub role: String,
    /// The first line of what it was asked.
    pub title: String,
    pub cwd: PathBuf,
    /// Who works on it now.
    pub backend: String,
    /// None for the default of the role or the backend.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub status: AgentStatus,
    /// The last thing it did, e.g. "Bash: cargo test".
    pub doing: Option<String>,
    /// The model that the backend said it used, when `model` is None.
    #[serde(default)]
    pub used_model: Option<String>,
    /// Of all those that worked on it and ended.
    #[serde(default)]
    pub usage: Usage,
    pub started_at: Millis,
    pub ended_at: Option<Millis>,
    /// Since when it can't go on, while it is stalled. The next stall of the
    /// same agent is another one.
    #[serde(default)]
    pub stalled_at: Option<Millis>,
    /// What it left running in the background, while it works or waits for it.
    #[serde(default)]
    pub background: Vec<BackgroundCommand>,
    /// Whether it ended its turn and only waits for them: then it goes on.
    #[serde(default)]
    pub waits: bool,
    #[serde(default)]
    pub delegated: Delegated,
}

/// Whether a session asked for an agent: then they can write to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delegated {
    /// The user or a workflow did.
    #[default]
    No,
    /// It waits for the answer.
    Yes,
    /// It does something else, and is told when the agent ends.
    Notify,
}

/// What a session and an agent that it delegated to say to each other. Shown
/// as `m12`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMessage {
    pub id: i64,
    pub agent: AgentId,
    pub session: SessionId,
    /// For the agent, or else for the session.
    pub to_agent: bool,
    pub kind: MessageKind,
    pub text: String,
    pub at: Millis,
    pub read: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// What one of them wrote.
    Text,
    /// better-code says that the agent ended, and how.
    End,
    /// better-code says that the agent can't go on without the user.
    Stalled,
}

/// A command that an agent left running in the background.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundCommand {
    /// The tool call that started it, to stop it. None if it is not known.
    pub tool: Option<String>,
    /// The command in a line, or what it is.
    pub command: String,
    pub since: Millis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Running,
    /// It cannot go on. The user hands its work over to another one, or stops it.
    Stalled {
        reason: StallReason,
        detail: String,
    },
    Done,
    Failed {
        error: String,
    },
    /// By the user.
    Stopped,
    /// The core stopped while it worked.
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StallReason {
    /// It said nothing for too long.
    Silent,
    UsageLimit,
}

impl Agent {
    /// Whether its work is not over yet.
    pub fn active(&self) -> bool {
        matches!(self.status, AgentStatus::Running | AgentStatus::Stalled { .. })
    }

    /// Whether it is stopped until the user does something.
    pub fn needs_user(&self) -> bool {
        matches!(self.status, AgentStatus::Stalled { .. })
    }
}

/// Which agent does some work. What is missing is up to the role or the backend.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentChoice {
    /// `claude` if missing.
    pub backend: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Something that runs agents, and what it can be asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendInfo {
    pub name: String,
    /// The usual ones: others may work too.
    pub models: Vec<String>,
    pub default_model: Option<String>,
    /// Empty if it has none.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    /// How it was set up. `None` for the ones that are always there.
    #[serde(default)]
    pub spec: Option<Value>,
}

/// What comes after the reply to [`crate::Request::WatchAgent`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentUpdate {
    /// In order; first, everything that it did until now.
    Entries(Vec<Entry>),
    /// Its work is over: this is the last one.
    End { agent: Box<Agent>, answer: Option<String> },
}

/// A short message for the other agents of the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: NoteId,
    pub project: ProjectId,
    pub session: Option<SessionId>,
    pub agent: Option<AgentId>,
    /// Who left it, e.g. "review (codex)".
    pub author: String,
    pub kind: NoteKind,
    pub title: String,
    pub body: String,
    pub at: Millis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    #[default]
    Info,
    Risk,
    Nit,
    Handoff,
    /// The verdict of somebody who checked something.
    ResultOk,
    ResultFail,
}

/// Longer ones belong in the body.
pub const NOTE_TITLE_MAX: usize = 300;
