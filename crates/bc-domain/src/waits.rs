//! What waits for the user, and how it is said. The app and the remote control
//! share it, so that both show the same.

pub mod flow;
pub mod plan;

use std::collections::HashSet;
use std::path::Path;

use bc_proto::{
    Activity, Agent, AgentStatus, Flow, Millis, Plan, PlanRef, ProjectId, Question, QuestionId, Session,
    SessionId, SessionKind, SessionStatus, Snapshot, StallReason,
};

/// One word for what a session is doing, whatever part of it says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Permission,
    Waiting,
    /// Ended its turn, and background work of its own still runs.
    Background,
    Working,
    Compacting,
    Idle,
    Ended(u32),
    Interrupted,
}

pub fn state(session: &Session) -> State {
    match session.status {
        SessionStatus::Ended { code } => State::Ended(code),
        SessionStatus::Interrupted => State::Interrupted,
        SessionStatus::Running => match session.live.state {
            Activity::Idle => State::Idle,
            Activity::Working => State::Working,
            Activity::Permission => State::Permission,
            // The user knows that it ended its turn: nothing is asked of them.
            Activity::Waiting if session.live.seen => State::Idle,
            Activity::Waiting => State::Waiting,
            Activity::Background => State::Background,
            Activity::Compacting => State::Compacting,
        },
    }
}

impl State {
    pub fn describe(self) -> String {
        match self {
            State::Permission => "Needs permission".into(),
            State::Waiting => "Waiting for you".into(),
            State::Background => "Waiting for background work".into(),
            State::Working => "Working".into(),
            State::Compacting => "Compacting".into(),
            State::Idle => "Idle".into(),
            State::Ended(0) => "Ended".into(),
            State::Ended(code) => format!("Ended with code {code}"),
            State::Interrupted => "Interrupted".into(),
        }
    }
}

/// The name of a session. Claude Code starts its titles with a symbol that
/// spins; the state is shown separately. Shells without a title go by their
/// directory.
pub fn label(session: &Session) -> String {
    if session.name.is_none()
        && let Some(title) = &session.title
    {
        let mut chars = title.chars();
        let spins = chars.next().is_some_and(|c| {
            matches!(c, '\u{2800}'..='\u{28ff}' | '✳' | '✶' | '✻' | '✽' | '✢' | '·' | '*' | '●' | '○')
        });
        let rest = chars.as_str();
        let text = if spins && rest.starts_with(' ') { rest.trim() } else { title.trim() };
        if !text.is_empty() {
            return text.to_owned();
        }
    }
    match (session.name.as_deref(), session.kind) {
        (Some(name), _) => name.to_owned(),
        (None, SessionKind::Claude) => "Claude".into(),
        (None, SessionKind::Shell) => folder_name(&session.cwd),
    }
}

/// Markdown where only plain text can be shown.
pub fn plain(text: &str) -> String {
    text.trim().replace("**", "").replace('`', "")
}

pub fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default()
}

/// The agents that learn from the work and read the files for the memory.
/// They are not shown in the lists of the work: they never ask for anything.
pub fn is_memory_work(agent: &Agent) -> bool {
    matches!(agent.role.as_str(), "memory" | "memory-scan")
}

/// Why an agent does not go on, or how it failed.
pub fn agent_problem(agent: &Agent) -> Option<String> {
    let (what, detail) = match &agent.status {
        AgentStatus::Stalled { reason: StallReason::Silent, detail } => {
            (format!("{} went silent", agent.backend), detail)
        }
        AgentStatus::Stalled { reason: StallReason::UsageLimit, detail } => {
            (format!("{} reached its usage limit", agent.backend), detail)
        }
        AgentStatus::Failed { error } => ("It failed".to_owned(), error),
        _ => return None,
    };
    Some(if detail.trim().is_empty() { what } else { format!("{what}: {}", detail.trim()) })
}

/// Something that is stopped until the user does something.
#[derive(Clone, Debug, PartialEq)]
pub enum Wait {
    Session(Session),
    Question(Question),
    Agent(Agent),
    /// The work of a session on a task, or a stage of a plan.
    Flow(Box<Flow>),
    /// To start, or to try again.
    Plan(Box<Plan>),
}

/// Who waits, and since when: a second wait is not the first one.
pub type WaitKey = (String, Millis);

impl Wait {
    pub fn key(&self) -> WaitKey {
        match self {
            Wait::Session(s) => (s.id.clone(), s.live.since),
            Wait::Question(q) => (question_key(q.id), q.asked_at),
            Wait::Agent(a) => (format!("agent-{}", a.id), a.stalled_at.unwrap_or(a.started_at)),
            Wait::Flow(f) => (flow_key(&f.id), f.since),
            Wait::Plan(p) => (plan_key(&p.id), plan::waits_since(p).unwrap_or(p.created_at)),
        }
    }

    pub fn project(&self) -> ProjectId {
        match self {
            Wait::Session(s) => s.project,
            Wait::Question(q) => q.project,
            Wait::Agent(a) => a.project,
            Wait::Flow(f) => f.project,
            Wait::Plan(p) => p.project,
        }
    }

    /// The session to go to: the one that waits or the one behind it.
    pub fn session(&self) -> Option<&SessionId> {
        match self {
            Wait::Session(s) => Some(&s.id),
            Wait::Question(q) => q.session.as_ref(),
            Wait::Agent(a) => a.session.as_ref(),
            Wait::Flow(f) => f.session.as_ref(),
            Wait::Plan(_) => None,
        }
    }

    /// The work of a plan that it is about.
    pub fn plan(&self, snapshot: &Snapshot) -> Option<PlanRef> {
        let of_session = |id: &SessionId| snapshot.session(id)?.plan.clone();
        let of = match self {
            Wait::Session(s) => s.plan.clone(),
            Wait::Question(q) => match &q.agent {
                Some(agent) => snapshot.agent(agent).and_then(|agent| agent.plan.clone()),
                None => q.session.as_ref().and_then(of_session),
            },
            Wait::Agent(a) => a.plan.clone(),
            Wait::Flow(f) => f.plan.clone(),
            Wait::Plan(p) => {
                let mut broken = plan::broken(p);
                let stage = broken.next().filter(|_| broken.next().is_none()).map(|stage| stage.id.clone());
                Some(PlanRef { plan: p.id.clone(), stage })
            }
        };
        of.filter(|of| snapshot.plan(&of.plan).is_some())
    }

    /// Who waits, in a few words.
    pub fn title(&self, snapshot: &Snapshot) -> String {
        match self {
            Wait::Session(s) => label(s),
            Wait::Agent(a) => format!("{}: {}", a.role, a.title),
            Wait::Flow(f) => match f.plan.as_ref().filter(|of| snapshot.plan(&of.plan).is_some()) {
                Some(of) => plan::work_title(snapshot, of),
                None => flow::title(f),
            },
            Wait::Plan(p) => p.label().to_owned(),
            Wait::Question(q) => match q.agent.as_ref().and_then(|id| snapshot.agent(id)) {
                Some(agent) => format!("{}: {}", agent.role, agent.title),
                None => {
                    q.session.as_ref().and_then(|id| snapshot.session(id)).map_or("A question".into(), label)
                }
            },
        }
    }

    /// What it needs, in one text.
    pub fn message(&self) -> String {
        match self {
            Wait::Session(session) => match (&session.live.permission, &session.live.message) {
                (Some(p), _) if p.summary.trim().is_empty() => format!("Wants to use {}", p.tool),
                (Some(p), _) => format!("{}: {}", p.tool, p.summary.trim()),
                (None, Some(message)) if !message.trim().is_empty() => message.trim().to_owned(),
                _ => state(session).describe(),
            },
            Wait::Question(q) => q.text.trim().to_owned(),
            Wait::Agent(a) => agent_problem(a).unwrap_or_default(),
            Wait::Flow(f) => f.reason.clone().unwrap_or_else(|| flow::stage_sentence(f)),
            Wait::Plan(p) => plan::wait_message(p),
        }
    }
}

/// What the wait of a question is called.
pub fn question_key(question: QuestionId) -> String {
    format!("question-{question}")
}

/// What the wait of a flow is called.
pub fn flow_key(session: &str) -> String {
    format!("flow-{session}")
}

/// What the wait of a plan is called.
pub fn plan_key(plan: &str) -> String {
    format!("plan-{plan}")
}

/// Whether a session waits by itself, and not as a part of its flow.
pub fn waits(snapshot: &Snapshot, session: &Session) -> bool {
    session.needs_user() && stopped(snapshot, session)
}

/// Whether a session does not go on by itself, also if the user knows it
/// already, and its flow says nothing else.
pub fn stopped(snapshot: &Snapshot, session: &Session) -> bool {
    let flow = snapshot.session_flow(&session.id);
    session.stopped() && flow::shown_stage(session, flow).is_none()
}

/// What waits for the user. First what blocks work that is half done, then
/// the sessions that ended their turn; the longest wait first.
pub fn inbox(snapshot: &Snapshot) -> Vec<Wait> {
    let sessions = snapshot.sessions.iter().filter(|s| waits(snapshot, s)).cloned().map(Wait::Session);
    let questions = snapshot.questions.iter().cloned().map(Wait::Question);
    let agents =
        snapshot.agents.iter().filter(|a| a.needs_user() && !is_memory_work(a)).cloned().map(Wait::Agent);
    let flows = snapshot.flows.iter().filter(|f| f.needs_user()).cloned().map(|f| Wait::Flow(f.into()));
    let plans = snapshot.plans.iter().filter(|p| plan::waits_since(p).is_some()).cloned();
    let plans = plans.map(|p| Wait::Plan(p.into()));
    let mut waits: Vec<_> = sessions.chain(questions).chain(agents).chain(flows).chain(plans).collect();
    waits.sort_by_key(|wait| {
        let turn = matches!(wait, Wait::Session(s) if state(s) != State::Permission);
        (turn, wait.key().1)
    });
    waits
}

pub fn wait_keys(waits: &[Wait]) -> HashSet<WaitKey> {
    waits.iter().map(Wait::key).collect()
}

pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}
