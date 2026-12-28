//! What the UI shows about the state, as plain functions.

pub mod checks;
pub mod flow;
pub mod memory;
pub mod plan;
pub mod usage;

pub use bc_domain::approval as review;

use std::path::{Path, PathBuf};

pub use bc_domain::waits::{
    State, Wait, WaitKey, agent_problem, first_line, flow_key, folder_name, inbox, is_memory_work, label,
    plain, plan_key, question_key, state, stopped, wait_keys, waits,
};
use bc_proto::{
    Agent, AgentStatus, Flow, Millis, PlanRef, Project, ProjectId, Session, SessionStatus, Snapshot, Stage,
};
use gpui_kit::component::dock::{PanelInfo, PanelState};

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

/// The agents that a session of a plan started, in the same order.
pub fn agents_of_session<'a>(snapshot: &'a Snapshot, session: &str) -> Vec<&'a Agent> {
    let of = |a: &&Agent| !is_memory_work(a) && a.session.as_deref() == Some(session);
    let mut agents: Vec<_> = snapshot.agents.iter().filter(of).collect();
    agents.sort_by_key(|a| !a.active());
    agents
}

/// One word for the state of an agent.
pub fn agent_state(agent: &Agent) -> &'static str {
    match agent.status {
        AgentStatus::Running if agent.waits => "Waiting for a background command",
        AgentStatus::Running => "Working",
        AgentStatus::Stalled { .. } => "Needs you",
        AgentStatus::Done => "Done",
        AgentStatus::Failed { .. } => "Failed",
        AgentStatus::Stopped => "Stopped",
        AgentStatus::Interrupted => "Interrupted",
    }
}

/// What it does now. While it waits, the last thing that it did says nothing.
pub fn agent_doing(agent: &Agent) -> Option<String> {
    agent.doing.clone().filter(|_| !agent.waits)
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

/// A path as people write it.
pub fn short_path(path: &Path) -> String {
    match std::env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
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
    use std::collections::HashSet;

    use bc_proto::{Activity, Folder, Live, Permission, Question, SessionKind, StallReason};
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
            used_model: None,
            usage: Default::default(),
            started_at: 1,
            ended_at: None,
            stalled_at: None,
            background: vec![],
            waits: false,
            delegated: Default::default(),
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
            Some(Permission { id: 1, tool: "Bash".into(), summary: "rm -r x".into(), can_remember: true });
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
        s.live.seen = true;
        assert_eq!(detail(&s, None, None), "Idle", "the user looked at it");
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
        for stage in [Stage::Stopped, Stage::AskChecks, Stage::Approval] {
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
