//! A core that remembers what it is asked and answers what the test says.

use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use bc_proto::{
    Agent, AgentStatus, AgentUpdate, BackendInfo, Choices, Cleaned, Flow, Folder, Found, Frame, Hello,
    HookOutput, Imported, Kept, Live, Memory, MemoryAction, MemoryDraft, MemoryEvent, MemoryKeywords,
    MemoryKind, MemoryRevision, MemorySource, Note, NoteKind, Plan, PlanCheck, PlanRef, PlanSpec, PlanStage,
    PlanStatus, Project, PromptInfo, Proposal, Proposed, Provenance, Question, Reply, Request, SearchMethod,
    Session, SessionKind, SessionStatus, Snapshot, Stage, StageSpec, StageStatus, Task, UnixListener,
    UnixStream, UsageReport, Usd, now, receive, send,
};
use serde_json::{Value, json};
use tempfile::TempDir;

type Answer = Box<dyn Fn(&Request) -> Option<Reply> + Send + Sync>;
/// What comes after the reply to a request that takes the connection.
type OnStream = Box<dyn Fn(&Request, UnixStream) + Send + Sync>;

pub struct Core {
    pub home: TempDir,
    requests: Arc<Mutex<Vec<Value>>>,
}

/// Short, because the path of a Unix socket can't be long.
pub fn home() -> TempDir {
    tempfile::Builder::new().prefix("bc").tempdir_in("/tmp").unwrap()
}

impl Core {
    pub fn new() -> Self {
        Self::with(Hello::new(), |_| None, on_stream)
    }

    /// `answer` goes before the default answers.
    pub fn answering(answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static) -> Self {
        Self::with(Hello::new(), answer, on_stream)
    }

    pub fn attaching(on_attach: impl Fn(UnixStream) + Send + Sync + 'static) -> Self {
        Self::with(Hello::new(), |_| None, move |_, stream| on_attach(stream))
    }

    pub fn with(
        hello: Hello,
        answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static,
        on_stream: impl Fn(&Request, UnixStream) + Send + Sync + 'static,
    ) -> Self {
        Self::at(home(), hello, answer, on_stream)
    }

    /// In the place of another core that is gone, for example.
    pub fn at(
        home: TempDir,
        hello: Hello,
        answer: impl Fn(&Request) -> Option<Reply> + Send + Sync + 'static,
        on_stream: impl Fn(&Request, UnixStream) + Send + Sync + 'static,
    ) -> Self {
        let listener = UnixListener::bind(home.path().join("core.sock")).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shared: Arc<(Hello, Answer, OnStream)> = Arc::new((hello, Box::new(answer), Box::new(on_stream)));
        let (log, socket) = (requests.clone(), home.path().join("core.sock"));
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (shared, log, socket) = (shared.clone(), log.clone(), socket.clone());
                thread::spawn(move || serve(stream.unwrap(), &shared, &log, &socket));
            }
        });
        Self { home, requests }
    }

    pub fn bc(&self, args: &[&str]) -> Output {
        bc(self.home.path(), args).output().unwrap()
    }

    /// Runs it and returns what it printed; it must succeed.
    #[track_caller]
    pub fn ok(&self, args: &[&str]) -> String {
        let output = self.bc(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    /// Runs it and returns its error; it must fail as commands do.
    #[track_caller]
    pub fn error(&self, args: &[&str]) -> String {
        let output = self.bc(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        stderr(&output).strip_prefix("bcode: ").expect("errors start with bcode:").trim_end().into()
    }

    /// The requests so far, except those that only look.
    pub fn requests(&self) -> Vec<Value> {
        let requests = self.requests.lock().unwrap();
        requests.iter().filter(|r| r["op"] != "snapshot" && r["op"] != "subscribe").cloned().collect()
    }
}

pub fn bc(home: &Path, args: &[impl AsRef<OsStr>]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bcode"));
    command.args(args).env("BC_HOME", home).stdin(Stdio::null());
    // The tests may run inside a session.
    for var in ["BC_SESSION", "BC_AGENT_ID", "BC_RUN", "CLAUDE_PROJECT_DIR", "NO_COLOR"] {
        command.env_remove(var);
    }
    command.env("CLAUDE_CONFIG_DIR", home);
    command
}

pub fn run_with_input(mut command: Command, input: &[u8]) -> Output {
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// With an input that stays open and brings nothing.
pub fn run_with_open_pipe(mut command: Command) -> Output {
    let mut child =
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _open = child.stdin.take();
    child.wait_with_output().unwrap()
}

/// With nobody reading what it prints.
pub fn run_without_reader(mut command: Command) -> Output {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    child.wait_with_output().unwrap()
}

pub fn stdout(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn serve(
    mut stream: UnixStream,
    (hello, answer, on_stream): &(Hello, Answer, OnStream),
    log: &Mutex<Vec<Value>>,
    socket: &Path,
) {
    let Ok(Some(_)) = receive::<Hello>(&mut stream) else { return };
    send(&mut stream, hello).unwrap();
    while let Ok(Some(request)) = receive::<Request>(&mut stream) {
        log.lock().unwrap().push(serde_json::to_value(&request).unwrap());
        let reply = answer(&request).unwrap_or_else(|| default_answer(&request));
        let accepted = !matches!(reply, Reply::Error(_));
        if accepted && matches!(request, Request::Shutdown { .. }) {
            std::fs::remove_file(socket).unwrap();
        }
        // The client may have left without waiting.
        let _ = send(&mut stream, &reply);
        let takes =
            matches!(request, Request::Attach { .. } | Request::WatchAgent { .. } | Request::Subscribe);
        if accepted && takes {
            return on_stream(&request, stream);
        }
    }
}

/// An agent that ends at once.
fn on_stream(request: &Request, mut stream: UnixStream) {
    if let Request::WatchAgent { .. } = request {
        let agent = Agent { status: AgentStatus::Done, ..agent("a1b2") };
        end(&mut stream, agent, Some("All good."));
    }
}

pub fn end(stream: &mut UnixStream, agent: Agent, answer: Option<&str>) {
    let end = AgentUpdate::End { agent: agent.into(), answer: answer.map(Into::into) };
    let _ = send(stream, &end);
}

fn default_answer(request: &Request) -> Reply {
    match request {
        Request::Snapshot | Request::Subscribe => Reply::Snapshot(snapshot()),
        Request::StartSession(_) | Request::Resume { .. } => Reply::Session(Box::new(session("n3w1"))),
        Request::CreateProject { .. }
        | Request::AddFolder { .. }
        | Request::UpdateFolder { .. }
        | Request::RemoveFolder { .. } => Reply::Project(snapshot().projects.remove(0)),
        Request::ReadScreen { .. } => Reply::Text("line 1\nline 2".into()),
        Request::Hook { .. } => Reply::Hook(HookOutput { stdout: Some(json!({"decision": "block"})) }),
        Request::Ask { .. } => Reply::Question(snapshot().questions.remove(0)),
        Request::WaitAnswer { .. } => Reply::Answer(Some("Answer: Postgres (the recommended one)".into())),
        Request::SendMessage { .. } | Request::Messages { .. } => Reply::Messages(vec![]),
        Request::StartAgent(_) => Reply::Agent(agent("a1b2").into()),
        Request::WatchAgent { agent: id } => Reply::Agent(agent(id).into()),
        Request::AddNote { .. } => Reply::Notes(vec![note(14, NoteKind::Info)]),
        Request::Notes { .. } => {
            let risk = Note { body: "It can be empty.\nSee b.rs".into(), ..note(12, NoteKind::Risk) };
            Reply::Notes(vec![risk, note(13, NoteKind::ResultOk)])
        }
        Request::Backends => Reply::Backends(vec![BackendInfo {
            name: "claude".into(),
            models: vec!["opus".into(), "sonnet".into()],
            default_model: Some("sonnet".into()),
            efforts: vec!["low".into()],
            spec: None,
            default_effort: None,
        }]),
        Request::Resolve { .. } => Reply::Resolved { project: snapshot().projects.remove(0), folder: 1 },
        Request::AddTask { .. } | Request::UpdateTask { .. } => Reply::Task(task(14, None)),
        Request::StartFlow { .. } => Reply::Flow(flow("k3f9", Stage::Working).into()),
        Request::Ready { .. } => Reply::Ready { flow: flow("k3f9", Stage::Working).into(), missing: vec![] },
        Request::SetConfig { config, .. } => {
            Reply::Project(Project { config: config.clone(), ..snapshot().projects.remove(0) })
        }
        Request::Diff { root, .. } => Reply::Text(format!("diff of {}\r\n", root.display())),
        Request::PlanFile { file, .. } => Reply::Text(format!("the text of {file}\r\n")),
        Request::PlanFiles { .. } => Reply::Names(vec!["api.md".into(), "plan.yml".into()]),
        Request::PlanDir { plan, .. } => Reply::Text(format!("/none/plans/{plan}")),
        Request::CheckPlan { .. } => {
            let spec = plan("m9", PlanStatus::Draft).spec;
            let waves = vec![vec!["api".into()], vec!["web".into()]];
            let order = vec!["api".into(), "web".into()];
            Reply::PlanCheck(PlanCheck { spec, waves, order, notices: vec![] }.into())
        }
        Request::SubmitPlan { .. } => Reply::Plan(plan("m9-2", PlanStatus::Draft).into()),
        Request::CleanPlan { force, .. } | Request::RemovePlan { force, .. } => {
            let work = vec![Kept {
                repo: "api".into(),
                branch: "wip/m9-api".into(),
                commit: Some("1a2b3c4d5e6f".into()),
                worktree: None,
            }];
            let (kept, lost) = if *force { (vec![], work) } else { (work, vec![]) };
            Reply::Cleaned(Cleaned { kept, lost })
        }
        Request::PlanAgents { .. } => Reply::Agents(vec![]),
        Request::Settings | Request::ChangeSettings { .. } => Reply::Settings(Default::default()),
        Request::Prompts => Reply::Prompts(vec![prompt()]),
        Request::ExportConfig => Reply::Text("version: 1\n".into()),
        Request::ImportConfig { .. } => Reply::Imported(Imported { missing_projects: vec!["Other".into()] }),
        Request::Usage { .. } => Reply::Usage(UsageReport::default()),
        Request::Memory { action, .. } => remember(action),
        _ => Reply::Ok,
    }
}

fn prompt() -> PromptInfo {
    PromptInfo {
        key: "workflow.reject".into(),
        description: "When the user sends the work back".into(),
        default: "No: {{ feedback }}".into(),
        text: Some("Again: {{ feedback".into()),
        variables: vec!["feedback".into()],
        problem: Some("line 1: unexpected end".into()),
    }
}

fn remember(action: &MemoryAction) -> Reply {
    let proposal = |id| Proposal {
        id,
        project: 1,
        draft: memory(1).draft,
        by: Provenance { source: MemorySource::Scan, ..memory(1).by },
        at: now() - 3 * 60_000 - 500,
        similar: vec![memory(1)],
    };
    match action {
        MemoryAction::Search { .. } => Reply::Found(Found { memories: vec![memory(3)], ..Found::default() }),
        MemoryAction::Get { memory: id } | MemoryAction::Edit { memory: id, .. } => {
            Reply::Memory(Box::new(Memory { revision: 2, ..memory(*id) }))
        }
        MemoryAction::Pin { memory: id, .. } | MemoryAction::Confirm { memory: id } => {
            Reply::Memory(memory(*id).into())
        }
        MemoryAction::Add { .. } => Reply::Memory(memory(4).into()),
        MemoryAction::List { .. } | MemoryAction::Approve { .. } => {
            Reply::Memories(vec![Memory { pinned: true, ..memory(3) }, memory(4)])
        }
        MemoryAction::History { .. } => {
            let old = |revision, title: &str| MemoryRevision {
                replaced: None,
                revision,
                draft: MemoryDraft { title: title.into(), ..memory(1).draft },
                author: "you".into(),
                at: now() - 2 * 3_600_000,
            };
            Reply::Revisions(vec![old(1, "Dates are local"), old(2, "Dates are UTC")])
        }
        MemoryAction::SuggestKeywords { memories } => {
            let words = |id: &i64| MemoryKeywords { memory: *id, keywords: format!("words of {id}") };
            Reply::Keywords(memories.iter().map(words).collect())
        }
        MemoryAction::FillKeywords { keywords } => {
            Reply::Memories(keywords.iter().map(|one| memory(one.memory)).collect())
        }
        MemoryAction::Propose { .. } => Reply::Proposed(Proposed::New(proposal(7).into())),
        MemoryAction::Pending | MemoryAction::EditProposal { .. } => Reply::Proposals(vec![proposal(7)]),
        MemoryAction::Context { .. } => Reply::Text(String::new()),
        MemoryAction::Log { .. } => Reply::MemoryLog(vec![MemoryEvent {
            at: now() - 3 * 60_000 - 500,
            what: "recalled".into(),
            who: "you".into(),
            text: "dates".into(),
            count: Some(2),
            method: Some(SearchMethod::Model),
            note: None,
            cost: Usd::from_dollars(0.02),
            millis: Some(1500),
        }]),
        MemoryAction::Scan { .. } => Reply::Agent(agent("a1b2").into()),
        MemoryAction::Remove { .. } | MemoryAction::Reject { .. } => Reply::Ok,
    }
}

pub fn memory(id: i64) -> Memory {
    Memory {
        id,
        project: 1,
        draft: MemoryDraft {
            kind: MemoryKind::Convention,
            title: "Dates are UTC".into(),
            content: "Everywhere.\nSee dates.rs".into(),
            topic: Some("api/dates".into()),
            folder: None,
            keywords: "timezone zona horaria".into(),
        },
        pinned: false,
        by: Provenance { author: "review (codex)".into(), ..Provenance::default() },
        created_at: 1,
        updated_at: now() - 3 * 60_000 - 500,
        revision: 1,
        trust: Default::default(),
    }
}

/// The stage "api" runs, and then "web".
pub fn plan(id: &str, status: PlanStatus) -> Plan {
    let api = StageSpec { id: "api".into(), title: "The endpoint".into(), ..Default::default() };
    let web = StageSpec {
        id: "web".into(),
        folders: vec!["web".into()],
        depends_on: vec!["api".into()],
        ..Default::default()
    };
    let stage = |id: &str, status| PlanStage {
        id: id.into(),
        status,
        branch: format!("wip/m9-{id}"),
        ..Default::default()
    };
    Plan {
        id: id.into(),
        project: 1,
        spec: PlanSpec {
            name: id.into(),
            title: "Public API".into(),
            description: String::new(),
            base: None,
            max_parallel: 3,
            defaults: Default::default(),
            check_agents: Default::default(),
            conflict_agent: Default::default(),
            stages: vec![api, web],
            merge: Default::default(),
            finish: vec![],
        },
        status,
        stages: vec![stage("api", StageStatus::Running), stage("web", StageStatus::Pending)],
        repos: vec![],
        finish: vec![],
        created_at: now() - 3 * 60_000 - 500,
        started_at: Some(now() - 3 * 60_000 - 500),
        ended_at: None,
    }
}

/// The one of a stage of the plan "m9", which an agent does.
pub fn stage_flow(id: &str, stage: Stage) -> Flow {
    let work = PlanRef::stage("m9", id);
    Flow { session: None, agent: Some("a1b2".into()), plan: Some(work.clone()), ..flow(&work.flow(), stage) }
}

fn task(id: i64, session: Option<&str>) -> Task {
    Task {
        id,
        project: 1,
        session: session.map(Into::into),
        text: format!("Task {id}\nwith details"),
        created_at: now() - 3 * 60_000 - 500,
    }
}

pub fn flow(session: &str, stage: Stage) -> Flow {
    Flow {
        id: session.into(),
        session: Some(session.into()),
        agent: None,
        plan: None,
        project: 1,
        task: Some("Fix the login".into()),
        stage,
        revision: 5,
        since: now() - 3 * 60_000 - 500,
        summary: None,
        review: None,
        round: 0,
        max_rounds: 2,
        checks: vec![],
        dismissed: vec![],
        reason: None,
        repos: vec![],
    }
}

pub fn session(id: &str) -> Session {
    Session {
        id: id.into(),
        project: 1,
        folder: 1,
        kind: SessionKind::Claude,
        name: None,
        title: None,
        cwd: "/none/api".into(),
        status: SessionStatus::Running,
        claude_id: None,
        plan: None,
        usage: Default::default(),
        started_at: now() - 3 * 60_000 - 500,
        ended_at: None,
        live: Live::default(),
    }
}

/// It works on a review for the session "k3f9".
pub fn agent(id: &str) -> Agent {
    Agent {
        id: id.into(),
        project: 1,
        session: Some("k3f9".into()),
        plan: None,
        role: "review".into(),
        title: "Check the login".into(),
        cwd: "/none/api".into(),
        backend: "claude".into(),
        model: Some("opus".into()),
        effort: None,
        status: AgentStatus::Running,
        doing: Some("Bash: cargo test".into()),
        used_model: None,
        usage: Default::default(),
        started_at: now() - 3 * 60_000 - 500,
        ended_at: None,
        stalled_at: None,
        background: vec![],
        waits: false,
        delegated: Default::default(),
    }
}

fn note(id: i64, kind: NoteKind) -> Note {
    Note {
        id,
        project: 1,
        session: None,
        agent: None,
        author: "review (claude)".into(),
        kind,
        title: "a.rs:3 unwrap".into(),
        body: String::new(),
        at: now() - 3 * 60_000 - 500,
    }
}

/// Project "Shop" (1) with the folders "api" (1) and "web" (2); a running
/// session "k3f9" named "fix login", and an ended one, "b2c4"; a working
/// agent, "a1b2", and one that failed, "c3d4"; the question 12 of the session
/// and 13 of the agent; the tasks 12 for any session, and 13 for the running one.
pub fn snapshot() -> Snapshot {
    let folder = |id, alias: &str| Folder {
        id,
        alias: alias.into(),
        path: format!("/none/{alias}").into(),
        repo: None,
        primary: id == 1,
    };
    let folders = vec![folder(1, "api"), folder(2, "web")];
    let running = Session { name: Some("fix login".into()), ..session("k3f9") };
    let ended = Session {
        folder: 2,
        kind: SessionKind::Shell,
        status: SessionStatus::Ended { code: 2 },
        ..session("b2c4")
    };
    let failed = Agent {
        backend: "codex".into(),
        model: None,
        status: AgentStatus::Failed { error: "no credit".into() },
        ..agent("c3d4")
    };
    let choices = Choices { options: vec!["Postgres".into(), "SQLite".into()], recommended: 0, many: false };
    let question = Question {
        id: 12,
        project: 1,
        session: Some("k3f9".into()),
        agent: None,
        text: "Which database?".into(),
        choices: Some(choices),
        asked_at: now() - 3 * 60_000 - 500,
    };
    let of_agent = Question {
        id: 13,
        agent: Some("a1b2".into()),
        text: "Why?\nTell me".into(),
        choices: None,
        ..question.clone()
    };
    Snapshot {
        seq: 1,
        projects: vec![Project {
            id: 1,
            name: "Shop".into(),
            folders,
            config: Default::default(),
            created_at: 0,
        }],
        sessions: vec![ended, running],
        agents: vec![failed, agent("a1b2")],
        questions: vec![question, of_agent],
        tasks: vec![task(12, None), task(13, Some("k3f9"))],
        flows: vec![],
        memory: vec![],
        settings: Default::default(),
        telegram: Default::default(),
        plans: vec![],
    }
}

pub fn write(stream: &mut UnixStream, frame: Frame) {
    frame.write(stream).unwrap();
}
