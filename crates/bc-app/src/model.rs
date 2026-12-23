//! What the UI shows about the state, as plain functions.

pub mod checks;
pub mod flow;
pub mod memory;
pub mod plan;
pub mod review;
pub mod usage;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use bc_proto::{
    Activity, Agent, AgentStatus, Flow, Millis, Plan, PlanRef, Project, ProjectId, Question, Session,
    SessionId, SessionKind, SessionStatus, Snapshot, Stage, StallReason,
};
use gpui_kit::component::dock::{PanelInfo, PanelState};

/// One word for what a session is doing, whatever part of it says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Permission,
    Waiting,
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
            Activity::Waiting => State::Waiting,
            Activity::Compacting => State::Compacting,
        },
    }
}

impl State {
    pub fn describe(self) -> String {
        match self {
            State::Permission => "Needs permission".into(),
            State::Waiting => "Waiting for you".into(),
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

/// What a session does, or the stage of its flow if that says more.
pub fn describe(session: &Session, flow: Option<&Flow>) -> String {
    match flow::shown_stage(session, flow) {
        Some(stage) => flow::stage(stage).into(),
        None => state(session).describe(),
    }
}

/// The second line of a session in a list: what it does and, when the project
/// has several folders, where.
pub fn detail(session: &Session, project: Option<&Project>, flow: Option<&Flow>) -> String {
    let live = &session.live;
    let doing = match state(session) {
        _ if flow::shown_stage(session, flow).is_some() => describe(session, flow),
        State::Permission => match &live.permission {
            Some(p) if !p.summary.trim().is_empty() => format!("{}: {}", p.tool, first_line(&p.summary)),
            Some(p) => p.tool.clone(),
            None => State::Permission.describe(),
        },
        State::Working => {
            let tool = live.tool.as_deref().map(first_line);
            match flow.map(|flow| flow.stage) {
                Some(stage @ Stage::Fixing) => {
                    let fixing = flow::stage(stage);
                    tool.map_or_else(|| fixing.into(), |tool| format!("{fixing}: {tool}"))
                }
                _ => tool.unwrap_or("Working").to_owned(),
            }
        }
        other => other.describe(),
    };
    let folder = project
        .filter(|p| p.folders.len() > 1)
        .and_then(|p| p.folders.iter().find(|f| f.id == session.folder));
    match folder.filter(|f| f.alias != label(session)) {
        Some(folder) => format!("{} · {doing}", folder.alias),
        None => doing,
    }
}

/// Markdown where only plain text can be shown.
pub fn plain(text: &str) -> String {
    text.trim().replace("**", "").replace('`', "")
}

fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default()
}

/// When the session got into its state.
pub fn changed_at(session: &Session) -> Millis {
    match session.status {
        SessionStatus::Running => session.live.since.max(session.started_at),
        _ => session.ended_at.unwrap_or(session.started_at),
    }
}

/// The same as [`ago`], to say in a sentence: "3m ago", or "now".
pub fn when(now: Millis, then: Millis) -> String {
    match ago(now, then) {
        text if text == "now" => text,
        text => format!("{text} ago"),
    }
}

pub fn ago(now: Millis, then: Millis) -> String {
    let minutes = (now - then).max(0) / 60_000;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// The agents that learn from the work and read the files for the memory.
/// They are not shown in the lists of the work: they never ask for anything.
pub fn is_memory_work(agent: &Agent) -> bool {
    matches!(agent.role.as_str(), "memory" | "memory-scan")
}

/// How many agents of a project learn from the work right now: the ones that
/// scan the files are not counted, they are shown in the memory panel.
pub fn learning(snapshot: &Snapshot, project: ProjectId) -> usize {
    snapshot
        .agents
        .iter()
        .filter(|a| a.project == project && a.role == "memory" && matches!(a.status, AgentStatus::Running))
        .count()
}

/// Whether some work is part of a plan that is there: it is shown under it.
fn is_of_plan(snapshot: &Snapshot, plan: Option<&PlanRef>) -> bool {
    plan.is_some_and(|of| snapshot.plan(&of.plan).is_some())
}

/// The sessions of a project that are not of its plans: running ones first,
/// each group oldest first.
pub fn project_sessions(snapshot: &Snapshot, project: i64) -> Vec<&Session> {
    let of = |s: &&Session| s.project == project && !is_of_plan(snapshot, s.plan.as_ref());
    let mut sessions: Vec<_> = snapshot.sessions.iter().filter(of).collect();
    sessions.sort_by_key(|s| !s.running());
    sessions
}

/// The agents of a session, or the ones of a project that neither a session in
/// it nor a plan started. The ones that work go first, each group oldest first.
pub fn agents<'a>(snapshot: &'a Snapshot, project: ProjectId, session: Option<&str>) -> Vec<&'a Agent> {
    let owner = |a: &Agent| a.session.clone().filter(|id| snapshot.session(id).is_some());
    let of = |a: &&Agent| {
        a.project == project
            && !is_memory_work(a)
            && !is_of_plan(snapshot, a.plan.as_ref())
            && owner(a).as_deref() == session
    };
    let mut agents: Vec<_> = snapshot.agents.iter().filter(of).collect();
    agents.sort_by_key(|a| !a.active());
    agents
}

/// One word for the state of an agent.
pub fn agent_state(agent: &Agent) -> &'static str {
    match agent.status {
        AgentStatus::Running => "Working",
        AgentStatus::Stalled { .. } => "Needs you",
        AgentStatus::Done => "Done",
        AgentStatus::Failed { .. } => "Failed",
        AgentStatus::Stopped => "Stopped",
        AgentStatus::Interrupted => "Interrupted",
    }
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

/// Who works, e.g. "codex · gpt-5".
pub fn worker(agent: &Agent) -> String {
    match &agent.model {
        Some(model) => format!("{} · {model}", agent.backend),
        None => agent.backend.clone(),
    }
}

/// What would end with the core, e.g. "2 sessions and 1 agent".
pub fn running(snapshot: &Snapshot) -> Option<String> {
    let count = |n: usize, what: &str| match n {
        0 => None,
        1 => Some(format!("1 {what}")),
        n => Some(format!("{n} {what}s")),
    };
    let sessions = count(snapshot.sessions.iter().filter(|s| s.running()).count(), "session");
    let agents = count(snapshot.agents.iter().filter(|a| a.active()).count(), "agent");
    match (sessions, agents) {
        (Some(sessions), Some(agents)) => Some(format!("{sessions} and {agents}")),
        (sessions, agents) => sessions.or(agents),
    }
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
            Wait::Question(q) => (format!("question-{}", q.id), q.asked_at),
            Wait::Agent(a) => (format!("agent-{}", a.id), a.started_at),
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

/// Whose work a flow is: the name of its plan or of its session.
pub fn flow_whose(snapshot: &Snapshot, flow: &Flow) -> String {
    match &flow.plan {
        Some(of) => snapshot.plan(&of.plan).map_or(of.plan.clone(), |plan| plan.label().to_owned()),
        None => {
            let session = flow.session.as_ref().and_then(|id| snapshot.session(id));
            session.map_or_else(String::new, label)
        }
    }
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
    let flow = snapshot.session_flow(&session.id);
    session.needs_user() && flow::shown_stage(session, flow).is_none()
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

/// A path as people write it.
pub fn short_path(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Adds directories to a list, ignoring the ones that are already in it.
pub fn add_folders(folders: &mut Vec<PathBuf>, new: impl IntoIterator<Item = PathBuf>) {
    for path in new {
        if !folders.contains(&path) {
            folders.push(path);
        }
    }
}

/// What a tab is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Subject<'a> {
    Session(&'a str),
    Agent(&'a str),
    Tasks(ProjectId),
    Review(&'a str),
    Plan(&'a str),
}

fn subject(info: &serde_json::Value) -> Option<Subject<'_>> {
    let id = |key| info.get(key).and_then(|v| v.as_str());
    let tasks = || info.get("tasks").and_then(|v| v.as_i64()).map(Subject::Tasks);
    id("session")
        .map(Subject::Session)
        .or_else(|| id("agent").map(Subject::Agent))
        .or_else(|| id("review").map(Subject::Review))
        .or_else(|| id("plan").map(Subject::Plan))
        .or_else(tasks)
}

/// Removes from a saved layout the tabs whose subject `keep` rejects. Groups
/// that end up empty are dropped when the layout is loaded.
pub fn prune_layout(mut state: PanelState, keep: &impl Fn(Subject) -> bool) -> PanelState {
    let gone = |child: &PanelState| match &child.info {
        PanelInfo::Panel(info) => subject(info).is_some_and(|subject| !keep(subject)),
        _ => false,
    };
    if let PanelInfo::Tabs { active_index } = &mut state.info {
        let before = state.children.iter().take(*active_index).filter(|c| gone(c)).count();
        *active_index -= before;
    }
    state.children.retain(|c| !gone(c));
    if let PanelInfo::Tabs { active_index } = &mut state.info {
        *active_index = (*active_index).min(state.children.len().saturating_sub(1));
    }
    state.children = state.children.into_iter().map(|c| prune_layout(c, keep)).collect();
    state
}

#[cfg(test)]
pub mod tests {
    use bc_proto::{Folder, Live, Permission};
    use serde_json::json;

    use super::flow::tests::flow;
    use super::*;

    pub fn project(id: i64, name: &str, folders: &[&str]) -> Project {
        let folder = |(ix, alias): (usize, &&str)| Folder {
            id: id * 10 + ix as i64,
            alias: alias.to_string(),
            path: format!("/work/{alias}").into(),
            repo: None,
            primary: ix == 0,
        };
        Project {
            id,
            name: name.into(),
            folders: folders.iter().enumerate().map(folder).collect(),
            config: Default::default(),
            created_at: 0,
        }
    }

    pub fn session(id: &str, project: i64, activity: Activity) -> Session {
        Session {
            id: id.into(),
            project,
            folder: project * 10,
            kind: SessionKind::Claude,
            name: None,
            title: None,
            cwd: "/work".into(),
            status: SessionStatus::Running,
            claude_id: None,
            plan: None,
            usage: Default::default(),
            started_at: 1,
            ended_at: None,
            live: Live { state: activity, since: 1, ..Live::default() },
        }
    }

    pub fn agent(id: &str, session: Option<&str>, status: AgentStatus) -> Agent {
        Agent {
            id: id.into(),
            project: 1,
            session: session.map(Into::into),
            role: "review".into(),
            title: "Look at the login".into(),
            cwd: "/work".into(),
            backend: "claude".into(),
            model: None,
            effort: None,
            status,
            plan: None,
            doing: None,
            usage: Default::default(),
            started_at: 1,
            ended_at: None,
        }
    }

    /// Answered with text.
    pub fn question(id: i64, session: Option<&str>, agent: Option<&str>) -> Question {
        Question {
            id,
            project: 1,
            session: session.map(Into::into),
            agent: agent.map(Into::into),
            text: "Which **one**?".into(),
            choices: None,
            asked_at: 2,
        }
    }

    #[test]
    fn label_drops_the_spinner_of_claude() {
        let mut s = session("a", 1, Activity::Idle);
        assert_eq!(label(&s), "Claude");
        for (title, expected) in [
            ("✳ Fix the tests", "Fix the tests"),
            ("⠐ Fix the tests", "Fix the tests"),
            ("*.rs", "*.rs"),
            ("~/dev", "~/dev"),
            ("✳ ", "Claude"),
        ] {
            s.title = Some(title.into());
            assert_eq!(label(&s), expected, "{title}");
        }
        s.name = Some("✳ mine".into());
        assert_eq!(label(&s), "✳ mine");
        let shell = Session { kind: SessionKind::Shell, ..session("a", 1, Activity::Idle) };
        assert_eq!(label(&shell), "work");
    }

    #[test]
    fn detail_names_the_folder_only_when_there_are_several() {
        let mut s = session("a", 1, Activity::Working);
        s.live.tool = Some("Bash: cargo test\n--all".into());
        assert_eq!(detail(&s, Some(&project(1, "p", &["api"])), None), "Bash: cargo test");
        assert_eq!(detail(&s, Some(&project(1, "p", &["api", "web"])), None), "api · Bash: cargo test");
        s.status = SessionStatus::Ended { code: 1 };
        assert_eq!(detail(&s, None, None), "Ended with code 1");
    }

    #[test]
    fn detail_of_a_permission_is_what_it_asks() {
        let mut s = session("a", 1, Activity::Permission);
        assert_eq!(detail(&s, None, None), "Needs permission");
        s.live.permission =
            Some(Permission { tool: "Bash".into(), summary: "rm -r x".into(), can_remember: true });
        assert_eq!(detail(&s, None, None), "Bash: rm -r x");
    }

    #[test]
    fn plain_text_has_no_marks() {
        assert_eq!(plain(" Is **a * b** in `web`? "), "Is a * b in web?");
    }

    #[test]
    fn relative_times() {
        let m = 60_000;
        for (elapsed, text) in
            [(-5, "now"), (m - 1, "now"), (m, "1m"), (59 * m, "59m"), (60 * m, "1h"), (1440 * m, "1d")]
        {
            assert_eq!(ago(elapsed, 0), text);
        }
    }

    #[test]
    fn inbox_puts_permissions_first_and_skips_ended_sessions() {
        let mut a = session("a", 1, Activity::Waiting);
        a.live.since = 1;
        let mut b = session("b", 1, Activity::Permission);
        b.live.since = 9;
        let mut c = session("c", 1, Activity::Waiting);
        c.status = SessionStatus::Interrupted;
        let d = session("d", 1, Activity::Working);
        let limit = AgentStatus::Stalled { reason: StallReason::UsageLimit, detail: String::new() };
        let snapshot = Snapshot {
            sessions: vec![a, b, c, d],
            questions: vec![question(7, Some("d"), None)],
            agents: vec![agent("x", None, AgentStatus::Running), agent("y", Some("d"), limit)],
            ..Snapshot::default()
        };
        let ids: Vec<_> = inbox(&snapshot).iter().map(|wait| wait.key().0).collect();
        assert_eq!(ids, ["agent-y", "question-7", "b", "a"]);
    }

    #[test]
    fn detail_tells_the_stage_of_a_flow() {
        let mut s = session("a", 1, Activity::Waiting);
        let told = |s: &Session, stage| detail(s, None, Some(&flow(&s.id, stage)));
        assert_eq!(told(&s, Stage::Checking), "Checking");
        assert_eq!(told(&s, Stage::Continuing), "Waiting for you");
        s.live.state = Activity::Working;
        s.live.tool = Some("Bash: ls".into());
        assert_eq!(told(&s, Stage::Working), "Bash: ls");
        assert_eq!(told(&s, Stage::Fixing), "Fixing: Bash: ls");
        s.live.state = Activity::Permission;
        assert_eq!(told(&s, Stage::Checking), "Needs permission");
    }

    #[test]
    fn a_session_with_a_flow_waits_once() {
        let ids = |activity, stage| -> Vec<_> {
            let sessions = vec![session("a", 1, activity)];
            let snapshot = Snapshot { sessions, flows: vec![flow("a", stage)], ..Snapshot::default() };
            inbox(&snapshot).iter().map(|wait| wait.key().0).collect()
        };
        for stage in [Stage::Stopped, Stage::Approval] {
            assert_eq!(ids(Activity::Waiting, stage), ["flow-a"], "{stage:?}");
        }
        assert!(ids(Activity::Waiting, Stage::Checking).is_empty());
        assert_eq!(ids(Activity::Waiting, Stage::Working), ["a"]);
        // A permission blocks whatever comes next.
        assert_eq!(ids(Activity::Permission, Stage::Checking), ["a"]);
        assert_eq!(ids(Activity::Permission, Stage::Approval), ["a", "flow-a"]);
    }

    #[test]
    fn a_flow_waits_with_its_task_and_its_reason() {
        let mut approval = flow("a", Stage::Approval);
        let wait = Wait::Flow(approval.clone().into());
        assert_eq!(wait.title(&Snapshot::default()), "Fix the login");
        assert_eq!(wait.message(), "Its changes wait for your approval");
        assert_eq!(wait.session().map(String::as_str), Some("a"));
        approval.reason = Some("The checks were skipped".into());
        assert_eq!(Wait::Flow(approval.into()).message(), "The checks were skipped");
    }

    #[test]
    fn running_counts_sessions_and_agents() {
        let mut snapshot = Snapshot::default();
        assert_eq!(running(&snapshot), None);
        snapshot.agents = vec![agent("a", None, AgentStatus::Running), agent("b", None, AgentStatus::Done)];
        assert_eq!(running(&snapshot).as_deref(), Some("1 agent"));
        snapshot.sessions = vec![session("a", 1, Activity::Idle), session("b", 1, Activity::Idle)];
        assert_eq!(running(&snapshot).as_deref(), Some("2 sessions and 1 agent"));
    }

    #[test]
    fn a_wait_says_who_and_what() {
        let limit = AgentStatus::Stalled { reason: StallReason::UsageLimit, detail: "Until 18:00".into() };
        let mut a = session("a", 1, Activity::Working);
        a.name = Some("Login".into());
        let snapshot =
            Snapshot { sessions: vec![a], agents: vec![agent("y", None, limit)], ..Snapshot::default() };
        let stalled = Wait::Agent(snapshot.agents[0].clone());
        assert_eq!(stalled.title(&snapshot), "review: Look at the login");
        assert_eq!(stalled.message(), "claude reached its usage limit: Until 18:00");
        for (session, agent, title) in [
            (Some("a"), Some("y"), "review: Look at the login"),
            (Some("a"), None, "Login"),
            (Some("gone"), Some("gone"), "A question"),
        ] {
            assert_eq!(Wait::Question(question(1, session, agent)).title(&snapshot), title);
        }
    }

    #[test]
    fn agents_go_with_the_session_that_started_them() {
        let snapshot = Snapshot {
            sessions: vec![session("a", 1, Activity::Idle)],
            agents: vec![
                agent("done", Some("a"), AgentStatus::Done),
                agent("runs", Some("a"), AgentStatus::Running),
                agent("alone", None, AgentStatus::Running),
                agent("orphan", Some("gone"), AgentStatus::Running),
            ],
            ..Snapshot::default()
        };
        let ids = |project, session| -> Vec<_> {
            agents(&snapshot, project, session).iter().map(|a| a.id.clone()).collect()
        };
        assert_eq!(ids(1, Some("a")), ["runs", "done"]);
        assert_eq!(ids(1, None), ["alone", "orphan"]);
        assert!(ids(2, None).is_empty());
    }

    #[test]
    fn a_wait_is_new_once() {
        let mut snapshot =
            Snapshot { sessions: vec![session("a", 1, Activity::Waiting)], ..Snapshot::default() };
        let before = wait_keys(&inbox(&snapshot));
        assert_eq!(before, HashSet::from([("a".to_owned(), 1)]));
        snapshot.sessions[0].live.since = 5;
        assert!(before.is_disjoint(&wait_keys(&inbox(&snapshot))));
    }

    #[test]
    fn running_sessions_go_first() {
        let mut ended = session("a", 1, Activity::Idle);
        ended.status = SessionStatus::Ended { code: 0 };
        let snapshot = Snapshot {
            sessions: vec![ended, session("b", 1, Activity::Idle), session("c", 2, Activity::Idle)],
            ..Snapshot::default()
        };
        let ids: Vec<_> = project_sessions(&snapshot, 1).iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
    }

    #[test]
    fn a_folder_is_added_once() {
        let mut folders = vec!["/a".into()];
        add_folders(&mut folders, ["/b".into(), "/a".into(), "/b".into()]);
        assert_eq!(folders, [PathBuf::from("/a"), "/b".into()]);
    }

    #[test]
    fn pruning_keeps_the_active_tab() {
        let panel = |id: &str| PanelState {
            panel_name: "session".into(),
            children: vec![],
            info: PanelInfo::panel(json!({ "session": id })),
        };
        let inbox = PanelState::new("inbox");
        let tabs = |active, children| PanelState {
            panel_name: "TabPanel".into(),
            children,
            info: PanelInfo::tabs(active),
        };
        let agent =
            PanelState { info: PanelInfo::panel(json!({ "agent": "a" })), ..PanelState::new("agent") };
        assert_eq!(subject(&json!({ "tasks": 3 })), Some(Subject::Tasks(3)));
        assert_eq!(subject(&json!({ "review": "a" })), Some(Subject::Review("a")));
        // An agent is not the session of the same name.
        let keep = |subject: Subject| subject == Subject::Session("a");
        let children = vec![panel("gone"), panel("a"), inbox, panel("gone"), agent];
        let pruned = prune_layout(tabs(2, children), &keep);
        assert_eq!(pruned.children.len(), 2);
        assert_eq!(pruned.info.active_index(), Some(1));
        let pruned = prune_layout(tabs(1, vec![panel("a"), panel("gone")]), &keep);
        assert_eq!(pruned.info.active_index(), Some(0));
        let root = PanelState { children: vec![pruned], ..PanelState::new("StackPanel") };
        assert_eq!(prune_layout(root, &|_| false).children[0].children.len(), 0);
    }

    #[test]
    fn a_memory_agent_that_stalls_asks_for_nothing_and_is_in_no_list() {
        let mut snapshot = Snapshot::default();
        let mut stalled = agent(
            "m1",
            None,
            AgentStatus::Stalled { reason: bc_proto::StallReason::Silent, detail: "quiet".into() },
        );
        stalled.role = "memory".into();
        snapshot.agents = vec![stalled];
        assert!(inbox(&snapshot).is_empty(), "an extraction that fails does not ask");
        assert!(agents(&snapshot, 1, None).is_empty(), "memory work is not in the list of the work");
    }

    #[test]
    fn only_the_agents_that_learn_from_the_work_count_as_learning() {
        let mut snapshot = Snapshot::default();
        let mut learn = agent("m1", None, AgentStatus::Running);
        learn.role = "memory".into();
        let mut scan = agent("s1", None, AgentStatus::Running);
        scan.role = "memory-scan".into();
        snapshot.agents = vec![learn, scan];
        assert_eq!(learning(&snapshot, 1), 1);
    }
}
