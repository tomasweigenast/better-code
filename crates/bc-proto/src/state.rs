//! The state clients show: a snapshot and the changes to it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    Agent, AgentId, Flow, FlowId, Plan, PlanId, PlanRef, ProjectConfig, ProjectMemory, Question, QuestionId,
    Settings, Task, TelegramStatus, Usage,
};

pub type ProjectId = i64;
pub type FolderId = i64;
/// Short and stable, e.g. "k3f9".
pub type SessionId = String;
/// Milliseconds since the Unix epoch.
pub type Millis = i64;

pub fn now() -> Millis {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as Millis)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// In the user's order; exactly one is primary.
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub config: ProjectConfig,
    pub created_at: Millis,
}

impl Project {
    pub fn primary(&self) -> Option<&Folder> {
        self.folders.iter().find(|f| f.primary).or(self.folders.first())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    /// Unique in the project.
    pub alias: String,
    pub path: PathBuf,
    /// Root of the git repository it is in, if any.
    pub repo: Option<PathBuf>,
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Claude,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    /// The process ended by itself or was killed.
    Ended {
        code: u32,
    },
    /// The core stopped while it ran.
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub project: ProjectId,
    pub folder: FolderId,
    pub kind: SessionKind,
    /// Given by the user.
    pub name: Option<String>,
    /// Set by the program running in it.
    pub title: Option<String>,
    pub cwd: PathBuf,
    pub status: SessionStatus,
    /// Claude Code's id of the conversation.
    pub claude_id: Option<String>,
    /// The stage that it does, if any.
    #[serde(default)]
    pub plan: Option<PlanRef>,
    /// Since it was started for the first time, without its agents.
    #[serde(default)]
    pub usage: Usage,
    pub started_at: Millis,
    pub ended_at: Option<Millis>,
    pub live: Live,
}

impl Session {
    pub fn running(&self) -> bool {
        self.status == SessionStatus::Running
    }

    /// What to call it in a list.
    pub fn label(&self) -> &str {
        let kind = match self.kind {
            SessionKind::Claude => "claude",
            SessionKind::Shell => "shell",
        };
        self.name.as_deref().or(self.title.as_deref()).unwrap_or(kind)
    }

    /// Whether it is stopped until the user does something. A turn that ended
    /// only needs them to look at it.
    pub fn needs_user(&self) -> bool {
        self.stopped() && !self.live.seen
    }

    /// Whether it does not go on by itself, also if the user knows it already.
    pub fn stopped(&self) -> bool {
        self.running() && matches!(self.live.state, Activity::Permission | Activity::Waiting)
    }

    /// Whether it waits only because it ended its turn, and nobody looked at it.
    pub fn ended_turn(&self) -> bool {
        self.needs_user() && self.live.state == Activity::Waiting && !self.live.asks
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    #[default]
    Idle,
    Working,
    /// Showing a permission dialog.
    Permission,
    /// Finished its turn, or asked something, and the user has not answered.
    Waiting,
    /// Ended its turn, but background work of its own is still running: Claude
    /// Code starts a new turn when that ends. Nobody is asked anything.
    Background,
    Compacting,
}

/// What a session is doing now. Mostly empty for shells.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub state: Activity,
    /// When `state` last changed.
    pub since: Millis,
    /// The running tool, e.g. "Bash: cargo test".
    pub tool: Option<String>,
    pub permission: Option<Permission>,
    /// The last thing Claude notified or answered, shortened.
    pub message: Option<String>,
    /// With [`Activity::Waiting`]: it asks for something in its terminal, so to
    /// look at it is not enough.
    #[serde(default)]
    pub asks: bool,
    /// With [`Activity::Waiting`]: the user looked at the turn that ended.
    #[serde(default)]
    pub seen: bool,
    /// Used part of the context window, 0 to 100.
    pub context: Option<f32>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Permission {
    /// Never used again, not even by another core.
    pub id: u64,
    pub tool: String,
    /// What it wants to do, e.g. the command.
    pub summary: String,
    pub can_remember: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The last event included.
    pub seq: u64,
    pub projects: Vec<Project>,
    /// Oldest first.
    pub sessions: Vec<Session>,
    /// The ones that work, and the last ones that did. Oldest first.
    pub agents: Vec<Agent>,
    /// The ones without an answer, oldest first.
    pub questions: Vec<Question>,
    /// The ones of a project are together and in order.
    #[serde(default)]
    pub tasks: Vec<Task>,
    /// At most one for each session, and one for each stage of a plan.
    #[serde(default)]
    pub flows: Vec<Flow>,
    /// Oldest first.
    #[serde(default)]
    pub plans: Vec<Plan>,
    #[serde(default)]
    pub memory: Vec<ProjectMemory>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub telegram: TelegramStatus,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Consecutive; a gap means that the client must subscribe again.
    pub seq: u64,
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Created or changed.
    Project(Project),
    ProjectRemoved(ProjectId),
    /// Created or changed.
    Session(Box<Session>),
    SessionRemoved(SessionId),
    /// Created or changed.
    Agent(Box<Agent>),
    AgentRemoved(AgentId),
    Question(Question),
    /// Answered, or not needed any more.
    QuestionClosed(QuestionId),
    /// The whole queue of a project.
    Queue {
        project: ProjectId,
        tasks: Vec<Task>,
    },
    /// Started or changed.
    Flow(Box<Flow>),
    /// Its work is over.
    FlowClosed(FlowId),
    /// Submitted or changed.
    Plan(Box<Plan>),
    PlanRemoved(PlanId),
    Memory(ProjectMemory),
    Settings(Settings),
    Telegram(TelegramStatus),
}

impl Snapshot {
    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == id)
    }

    pub fn question(&self, id: QuestionId) -> Option<&Question> {
        self.questions.iter().find(|q| q.id == id)
    }

    /// The queue of a project.
    pub fn tasks(&self, project: ProjectId) -> impl Iterator<Item = &Task> {
        self.tasks.iter().filter(move |t| t.project == project)
    }

    pub fn flow(&self, id: &str) -> Option<&Flow> {
        self.flows.iter().find(|f| f.id == id)
    }

    /// What a session does, also if it is a stage of a plan.
    pub fn session_flow(&self, session: &str) -> Option<&Flow> {
        self.flows.iter().find(|f| f.session.as_deref() == Some(session))
    }

    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.iter().find(|p| p.id == id)
    }

    /// What a project remembers, if it has something.
    pub fn memory(&self, project: ProjectId) -> Option<&ProjectMemory> {
        self.memory.iter().find(|m| m.project == project)
    }

    pub fn apply(&mut self, event: Event) {
        self.seq = event.seq;
        match event.change {
            Change::Project(p) => upsert(&mut self.projects, p, |a, b| a.id == b.id),
            Change::ProjectRemoved(id) => {
                self.projects.retain(|p| p.id != id);
                self.sessions.retain(|s| s.project != id);
                self.agents.retain(|a| a.project != id);
                self.questions.retain(|q| q.project != id);
                self.tasks.retain(|t| t.project != id);
                self.flows.retain(|f| f.project != id);
                self.plans.retain(|p| p.project != id);
                self.memory.retain(|m| m.project != id);
            }
            Change::Session(s) => upsert(&mut self.sessions, *s, |a, b| a.id == b.id),
            Change::SessionRemoved(id) => {
                self.sessions.retain(|s| s.id != id);
                self.flows.retain(|f| f.id != id);
            }
            Change::Agent(a) => upsert(&mut self.agents, *a, |a, b| a.id == b.id),
            Change::AgentRemoved(id) => self.agents.retain(|a| a.id != id),
            Change::Question(q) => upsert(&mut self.questions, q, |a, b| a.id == b.id),
            Change::QuestionClosed(id) => self.questions.retain(|q| q.id != id),
            Change::Queue { project, tasks } => {
                self.tasks.retain(|t| t.project != project);
                self.tasks.extend(tasks);
            }
            Change::Flow(f) => upsert(&mut self.flows, *f, |a, b| a.id == b.id),
            Change::FlowClosed(id) => self.flows.retain(|f| f.id != id),
            Change::Plan(p) => upsert(&mut self.plans, *p, |a, b| a.id == b.id),
            Change::PlanRemoved(id) => {
                self.plans.retain(|p| p.id != id);
                let of_it = |plan: &Option<PlanRef>| plan.as_ref().is_some_and(|plan| plan.plan == id);
                self.flows.retain(|f| !of_it(&f.plan));
                self.agents.iter_mut().filter(|a| of_it(&a.plan)).for_each(|a| a.plan = None);
                self.sessions.iter_mut().filter(|s| of_it(&s.plan)).for_each(|s| s.plan = None);
            }
            Change::Memory(m) => upsert(&mut self.memory, m, |a, b| a.project == b.project),
            Change::Settings(settings) => self.settings = settings,
            Change::Telegram(status) => self.telegram = status,
        }
    }
}

fn upsert<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T, &T) -> bool) {
    match list.iter_mut().find(|i| same(i, &item)) {
        Some(old) => *old = item,
        None => list.push(item),
    }
}
