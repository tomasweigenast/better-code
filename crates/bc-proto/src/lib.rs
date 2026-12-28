//! What the core and its clients (app, CLI, hooks) say to each other.
//!
//! A connection starts with a [`Hello`] from each side. Then the client sends
//! [`Request`]s and gets one [`Reply`] for each, in order. Three requests turn
//! the connection into a stream: [`Request::Subscribe`] is followed by
//! [`Event`]s, [`Request::WatchAgent`] by [`AgentUpdate`]s, and
//! [`Request::Attach`] by terminal frames.

mod agent;
mod memory;
mod plan;
mod question;
mod settings;
mod state;
mod telegram;
mod transcript;
mod usage;
mod wire;
mod workflow;

use std::fs::File;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use agent::*;
pub use memory::*;
pub use plan::*;
pub use question::*;
pub use settings::*;
pub use state::*;
pub use telegram::*;
pub use transcript::*;
pub use usage::*;
pub use wire::*;
pub use workflow::*;

/// Changes when old clients could no longer understand the core.
pub const PROTOCOL: u32 = 9;

/// The folder of the data, in the home directory of the user.
pub const HOME_DIR: &str = ".bc";
/// Where the data was before it moved to [`HOME_DIR`]. Only ever moved, never
/// created again.
pub const PREVIOUS_HOME_DIR: &str = ".better-code-next";
/// Written in the previous folder when moving it failed, with the reason.
pub const MOVE_FAILED_FILE: &str = "move-failed.txt";

/// Where all better-code data lives: `BC_HOME` if it is set, else [`home_in`].
pub fn home() -> PathBuf {
    match std::env::var_os("BC_HOME").filter(|d| !d.is_empty()) {
        Some(dir) => dir.into(),
        None => home_in(&std::env::home_dir().unwrap_or_default()),
    }
}

/// The folder of the data without `BC_HOME`, for a user whose home is `user`.
/// It is `~/.bc`, unless only the previous folder exists: then that one, until
/// the core moves it. Never writes, and never looks at any other folder.
pub fn home_in(user: &Path) -> PathBuf {
    let (current, previous) = (user.join(HOME_DIR), user.join(PREVIOUS_HOME_DIR));
    if current.exists() || !previous.exists() { current } else { previous }
}

/// One sentence for the user when the previous folder is still in use, or was
/// left behind. None when there is nothing to say, or with `BC_HOME`.
pub fn home_notice() -> Option<String> {
    if std::env::var_os("BC_HOME").is_some_and(|d| !d.is_empty()) {
        return None;
    }
    notice_in(&std::env::home_dir()?)
}

/// [`home_notice`] for a home directory `user`.
pub fn notice_in(user: &Path) -> Option<String> {
    let (current, previous) = (user.join(HOME_DIR), user.join(PREVIOUS_HOME_DIR));
    if !previous.is_dir() {
        return None;
    }
    let prev = format!("~/{PREVIOUS_HOME_DIR}");
    let cur = format!("~/{HOME_DIR}");
    if current.exists() {
        return Some(format!(
            "The data is in {cur}. {prev} is left behind because {cur} already existed, and better-code does not use it; you can delete it."
        ));
    }
    let worktrees = previous.join("worktrees").read_dir().is_ok_and(|mut dir| dir.next().is_some());
    let reason = match std::fs::read_to_string(previous.join(MOVE_FAILED_FILE)) {
        Ok(reason) => format!(" Moving it to {cur} failed: {}", reason.trim()),
        Err(_) => String::new(),
    };
    if core_running(&previous) {
        let plans = if worktrees { " Plans keep worktrees in it." } else { "" };
        return Some(format!(
            "better-code still uses {prev}, because a core is running there.{plans} It moves to {cur} when that core has ended and the next one starts.{reason}"
        ));
    }
    if worktrees {
        return Some(format!(
            "{prev} stays where it is: plans keep worktrees in it, and it moves to {cur} once they are removed.{reason}"
        ));
    }
    (!reason.is_empty()).then(|| reason.trim_start().to_owned())
}

/// Whether a core holds the lock of the folder.
fn core_running(dir: &Path) -> bool {
    use std::fs::TryLockError;
    File::open(dir.join("core.lock"))
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

pub fn socket_path() -> PathBuf {
    home().join("core.sock")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    /// Version of the program, for messages.
    pub version: String,
    pub pid: u32,
}

impl Hello {
    pub fn new() -> Self {
        Self { protocol: PROTOCOL, version: env!("CARGO_PKG_VERSION").into(), pid: std::process::id() }
    }
}

impl Default for Hello {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    /// Cell size in pixels, 0 if unknown.
    #[serde(default)]
    pub cell_width: u16,
    #[serde(default)]
    pub cell_height: u16,
}

impl Default for Size {
    fn default() -> Self {
        Self { cols: 120, rows: 40, cell_width: 0, cell_height: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewFolder {
    pub path: PathBuf,
    /// Defaults to the directory's name.
    #[serde(default)]
    pub alias: Option<String>,
}

/// Where a session starts: a folder of a project, or a directory that the
/// core maps to a project (see [`Request::Resolve`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Folder(FolderId),
    Directory(PathBuf),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartSession {
    pub place: Place,
    pub kind: SessionKind,
    #[serde(default)]
    pub name: Option<String>,
    /// Extra arguments for `claude`; for a shell, the command to run instead
    /// of an interactive shell.
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub size: Size,
    /// A session whose project and folder the new one takes, and whose
    /// directory it works in: where the session works now, not the folder.
    /// If it is unknown, `place` is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<SessionId>,
}

/// Where a `bcode` command runs, which tells who runs it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Origin {
    /// `BC_SESSION`.
    pub session: Option<SessionId>,
    /// `BC_AGENT_ID`.
    pub agent: Option<AgentId>,
    pub directory: PathBuf,
    /// Name or id, if the user gave one.
    pub project: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartAgent {
    pub origin: Origin,
    pub role: String,
    pub brief: String,
    /// Files whose content it gets with the brief. Relative to the directory.
    #[serde(default)]
    pub files: Vec<PathBuf>,
    #[serde(default)]
    pub choice: AgentChoice,
    /// Whether the session of `origin` does not wait, and is told when it ends.
    #[serde(default)]
    pub notify: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewNote {
    pub kind: NoteKind,
    pub title: String,
    pub body: String,
}

/// The answer to a permission dialog of Claude Code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAnswer {
    Allow,
    /// Only when [`Permission::can_remember`].
    AllowAlways,
    Deny,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// → [`Reply::Snapshot`], without subscribing.
    Snapshot,
    /// → [`Reply::Snapshot`], then every [`Event`] after it.
    Subscribe,
    /// Ends the core. Refused while sessions run, unless forced; they can be
    /// resumed later.
    Shutdown {
        force: bool,
    },

    /// The first folder is the primary one. → [`Reply::Project`]
    CreateProject {
        name: String,
        folders: Vec<NewFolder>,
    },
    RenameProject {
        project: ProjectId,
        name: String,
    },
    /// Forgets the project; never touches its directories. Refused while it
    /// has running sessions.
    DeleteProject {
        project: ProjectId,
    },
    /// → [`Reply::Project`]
    AddFolder {
        project: ProjectId,
        folder: NewFolder,
    },
    /// → [`Reply::Project`]
    UpdateFolder {
        folder: FolderId,
        alias: Option<String>,
        primary: bool,
    },
    /// Refused for the last folder. → [`Reply::Project`]
    RemoveFolder {
        folder: FolderId,
    },
    /// The project of a directory: the one named (or with the id) in
    /// `project`, or the one with the closest folder. → [`Reply::Resolved`]
    Resolve {
        directory: PathBuf,
        project: Option<String>,
    },

    /// → [`Reply::Session`]
    StartSession(StartSession),
    /// Types text into a session, and Enter if `submit`.
    Send {
        session: SessionId,
        text: String,
        submit: bool,
    },
    /// Refused if `permission` is not the one that the session shows.
    AnswerPermission {
        session: SessionId,
        /// [`Permission::id`]
        permission: u64,
        answer: PermissionAnswer,
    },
    /// The user looked at a session that ended its turn, so it no longer waits
    /// for them. Refused if it asks for something, or if it waits since another
    /// moment than `since`: that is a wait that they did not see.
    Seen {
        session: SessionId,
        /// [`Live::since`]
        since: Millis,
    },
    /// Ends the process; the session stays listed as ended.
    Kill {
        session: SessionId,
    },
    /// Runs an ended session again, under the same id; `claude` continues its
    /// conversation. → [`Reply::Session`]
    Resume {
        session: SessionId,
        size: Size,
    },
    RenameSession {
        session: SessionId,
        name: Option<String>,
    },
    /// Forgets a session that ended.
    RemoveSession {
        session: SessionId,
    },
    /// The text on the screen, plus up to `history` lines above. → [`Reply::Text`]
    ReadScreen {
        session: SessionId,
        history: usize,
    },
    /// Turns the connection into the session's terminal: [`Reply::Ok`], then
    /// [`Frame::Output`], [`Frame::Screen`], [`Frame::Size`] and
    /// [`Frame::Exit`] from the core, and [`Frame::Input`] and
    /// [`Frame::Size`] from the client. Attaching to an ended session shows
    /// its last screen, if the core still has it.
    Attach {
        session: SessionId,
        size: Size,
    },

    /// A Claude Code hook ran in a session. → [`Reply::Hook`]
    Hook {
        session: SessionId,
        /// `BC_RUN` of the process it comes from. The end of an earlier process
        /// can be reported when the next one already runs. Not checked if
        /// missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u64>,
        event: String,
        payload: Value,
    },
    /// Claude Code refreshed its status line.
    StatusLine {
        session: SessionId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u64>,
        payload: Value,
    },

    /// Asks the user something. → [`Reply::Question`]
    Ask {
        origin: Origin,
        text: String,
        #[serde(default)]
        choices: Option<Choices>,
        /// The open risks of the work that the question is about, by id; none
        /// of them if empty. None if the agent did not say.
        #[serde(default)]
        risks: Option<Vec<String>>,
    },
    /// Waits for an answer up to `millis`. → [`Reply::Answer`]
    WaitAnswer {
        question: QuestionId,
        millis: u64,
    },
    Answer {
        question: QuestionId,
        answer: Answer,
    },
    /// Whoever asked is told that there will be no answer.
    DismissQuestion {
        question: QuestionId,
    },

    /// Gives some work to a headless agent. → [`Reply::Agent`]
    StartAgent(StartAgent),
    /// Turns the connection into the transcript of an agent: [`Reply::Agent`],
    /// then [`AgentUpdate`]s until its work is over.
    WatchAgent {
        agent: AgentId,
    },
    /// From a session to an agent that it delegated to, or from such an agent
    /// to its session, which is `parent`. → [`Reply::Messages`], with the new one.
    SendMessage {
        origin: Origin,
        to: String,
        text: String,
    },
    /// What whoever asks was told, which is read from then on.
    /// → [`Reply::Messages`]
    Messages {
        origin: Origin,
        /// Only from this agent, for a session.
        agent: Option<AgentId>,
        /// Only what was not read yet, or else the last ones.
        unread: bool,
        /// It asks until something comes: its silence is not a hang.
        waits: bool,
    },
    /// The session of `origin` stopped waiting for an agent that it delegated
    /// to: it is told when it ends.
    NotifyEnd {
        origin: Origin,
        agent: AgentId,
    },
    StopAgent {
        agent: AgentId,
    },
    /// Stops the command that a headless agent runs, not the agent: the agent
    /// sees it fail and goes on. `tool` is the id of its tool call, or None for
    /// the one command that runs. Only for the user. → [`Reply::Text`]
    StopCommand {
        origin: Origin,
        agent: AgentId,
        tool: Option<String>,
    },
    /// Hands the work of an agent, running or stalled, over to another one.
    SwitchAgent {
        agent: AgentId,
        choice: AgentChoice,
    },
    /// Forgets an agent whose work is over.
    RemoveAgent {
        agent: AgentId,
    },
    /// → [`Reply::Backends`]
    Backends,
    /// Adds or changes a backend, or removes it without a `spec`. A `spec`
    /// that is a text is the name of a preset.
    SetBackend {
        name: String,
        spec: Option<Value>,
    },
    /// The backends that only need a name. → [`Reply::Presets`]
    Presets,

    /// → [`Reply::Settings`]
    Settings,
    /// Only for the user. `changes` has only what changes, in the form of
    /// [`Settings`]. All of it, or nothing. → [`Reply::Settings`]
    ChangeSettings {
        origin: Origin,
        changes: Value,
    },
    /// → [`Reply::Prompts`]
    Prompts,
    /// Only for the user. Without a text, the default is back. Refused if it
    /// would not work.
    SetPrompt {
        origin: Origin,
        key: String,
        text: Option<String>,
    },
    /// The settings, backends, prompts and the workflow of each project, as
    /// YAML. → [`Reply::Text`]
    ExportConfig,
    /// Only for the user. Each part that `text` has takes the place of what
    /// there is. All of it, or nothing. → [`Reply::Imported`]
    ImportConfig {
        origin: Origin,
        text: String,
    },

    /// What the project of whoever asks remembers.
    Memory {
        origin: Origin,
        action: MemoryAction,
    },
    /// What the work cost. → [`Reply::Usage`]
    Usage {
        #[serde(default)]
        filter: UsageFilter,
        by: UsageBy,
    },

    /// → [`Reply::Notes`], with the new one.
    AddNote {
        origin: Origin,
        note: NewNote,
    },
    /// Whoever does some work says that a risk that its checks found (`R1a2b3c`)
    /// is not real, and why.
    DismissRisk {
        origin: Origin,
        risk: String,
        reason: String,
    },
    /// The notes of the project, oldest first. → [`Reply::Notes`]
    Notes {
        origin: Origin,
    },

    /// Puts a task at the end of the queue. → [`Reply::Task`]
    AddTask {
        project: ProjectId,
        text: String,
        #[serde(default)]
        session: Option<SessionId>,
    },
    /// → [`Reply::Task`]
    UpdateTask {
        task: TaskId,
        text: String,
        session: Option<SessionId>,
    },
    /// Puts a task before the one that is `to`, from 0, in the queue without
    /// it.
    MoveTask {
        task: TaskId,
        to: usize,
    },
    RemoveTask {
        task: TaskId,
    },

    /// Refused if the session has one, or is busy. → [`Reply::Flow`]
    StartFlow {
        session: SessionId,
        start: FlowStart,
    },
    /// Forgets the flow. The session and the files stay as they are.
    StopFlow {
        flow: FlowId,
    },
    /// The session finished: what it did, in a few lines. The checks begin
    /// when its turn ends. `review` is what a human has to look at, at most
    /// [`REVIEW_MAX`] characters; without it, the last one is forgotten.
    /// → [`Reply::Ready`]
    Ready {
        origin: Origin,
        summary: String,
        #[serde(default)]
        review: Option<String>,
    },
    /// What changed in the project of whoever asks, without the patches.
    /// → [`Reply::Changes`]
    Changes {
        origin: Origin,
    },
    /// The patches of these files, as many as fit. Of a long one, a part. What
    /// an agent reads is remembered. → [`Reply::Diff`]
    ReadChanges {
        origin: Origin,
        files: Vec<String>,
        /// The first one is 1. Only for a file on its own.
        #[serde(default)]
        part: Option<usize>,
    },
    /// A message for the commit of a repository, by its name or root. It can
    /// be missing if there is only one.
    Propose {
        origin: Origin,
        repo: Option<String>,
        message: String,
    },
    /// What to do with the checks in [`Stage::Stopped`] and in
    /// [`Stage::AskChecks`]. Only the user skips them, or leaves it to the
    /// session.
    DecideChecks {
        origin: Origin,
        flow: FlowId,
        revision: u64,
        how: ChecksDecision,
    },
    /// What the session does with its own checks: while they run and the user
    /// writes to it, or once the user left it to the session.
    SessionChecks {
        origin: Origin,
        how: SessionChecks,
        /// Why they are not needed. Only to skip them, and then it has to be there.
        #[serde(default)]
        why: Option<String>,
    },
    /// Only for the user. The repositories that are missing in `commits` stay
    /// as they are. Refused, with the approval up to date, if the files are not
    /// the ones that were shown.
    Approve {
        origin: Origin,
        flow: FlowId,
        revision: u64,
        #[serde(default)]
        commits: Vec<RepoCommit>,
    },
    /// Sends the work back to whoever did it.
    Reject {
        flow: FlowId,
        revision: u64,
        #[serde(default)]
        feedback: String,
    },
    /// The uncommitted changes of a repository that a flow has, as a patch:
    /// all, or the ones of a file. → [`Reply::Text`]
    Diff {
        flow: FlowId,
        root: PathBuf,
        #[serde(default)]
        path: Option<String>,
    },
    /// Only for the user. → [`Reply::Project`]
    SetConfig {
        origin: Origin,
        project: ProjectId,
        config: ProjectConfig,
    },

    /// Saves a file of a plan: `plan.yml`, or one that it mentions.
    PutPlanFile {
        origin: Origin,
        plan: String,
        file: String,
        text: String,
    },
    /// → [`Reply::Text`]
    PlanFile {
        origin: Origin,
        plan: String,
        file: String,
    },
    /// The names of the files of a plan. → [`Reply::Names`]
    PlanFiles {
        origin: Origin,
        plan: String,
    },
    /// The directory with the files of a plan. → [`Reply::Text`]
    PlanDir {
        origin: Origin,
        plan: String,
    },
    /// → [`Reply::PlanCheck`]
    CheckPlan {
        origin: Origin,
        source: PlanSource,
    },
    /// Takes the place of one with that name that has not started.
    /// → [`Reply::Plan`]
    SubmitPlan {
        origin: Origin,
        source: PlanSource,
        start: bool,
    },
    /// Also goes on with one that was stopped.
    StartPlan {
        origin: Origin,
        plan: PlanId,
    },
    /// Stops a stage, or all of the plan. The files stay as they are.
    CancelPlan {
        origin: Origin,
        plan: PlanId,
        stage: Option<StageId>,
    },
    /// Goes on with a stage that did not finish, or with the end of the plan.
    RetryPlan {
        origin: Origin,
        plan: PlanId,
        stage: Option<StageId>,
    },
    /// Changes the acceptance criteria of stages that are neither running nor
    /// done. All or none. → [`Reply::Plan`]
    SetCriteria {
        origin: Origin,
        plan: PlanId,
        stages: Vec<StageCriteria>,
    },
    /// Changes a stage that is neither running nor done. → [`Reply::Plan`]
    EditStage {
        origin: Origin,
        plan: PlanId,
        stage: Box<StageSpec>,
    },
    /// → [`Reply::Plan`]
    EditPlan {
        origin: Origin,
        plan: PlanId,
        settings: Box<PlanSettings>,
    },
    /// Who runs the checks of a kind. What is missing stays as it is. With
    /// `everywhere`, also in the stages that chose another one, if they have
    /// not started. → [`Reply::Plan`]
    SetCheckAgent {
        origin: Origin,
        plan: PlanId,
        kind: StepKind,
        choice: AgentChoice,
        everywhere: bool,
    },
    /// Another agent goes on with a stage, whether it runs or not.
    SwitchStage {
        origin: Origin,
        plan: PlanId,
        stage: StageId,
        to: StageSwitch,
    },
    /// What a review agent says about one acceptance criterion of its stage,
    /// by its number from 1. → [`Reply::Ok`]
    Criterion {
        origin: Origin,
        number: usize,
        met: bool,
        basis: String,
    },
    /// Removes the worktrees and the branches of the stages. What nothing else
    /// has stays, unless `force`. → [`Reply::Cleaned`]
    CleanPlan {
        origin: Origin,
        plan: PlanId,
        force: bool,
    },
    /// Cleans it, and forgets it with its files. → [`Reply::Cleaned`]
    RemovePlan {
        origin: Origin,
        plan: PlanId,
        force: bool,
    },
    /// What a stage changed, without the patches. → [`Reply::Changes`]
    StageChanges {
        plan: PlanId,
        stage: StageId,
    },
    /// The patch of a stage in a repository, by its name: all, or the one of a
    /// file. → [`Reply::Text`]
    StageDiff {
        plan: PlanId,
        stage: StageId,
        repo: String,
        #[serde(default)]
        path: Option<String>,
    },
    /// The agents that worked for a plan, oldest first, also those that are no
    /// longer shown. → [`Reply::Agents`]
    PlanAgents {
        plan: PlanId,
        #[serde(default)]
        stage: Option<StageId>,
    },
    /// A hook of an agent that runs Claude Code. → [`Reply::Hook`]
    AgentHook {
        agent: AgentId,
        event: String,
        payload: Value,
    },

    /// Only for the user: sets up the remote control.
    Telegram {
        origin: Origin,
        action: TelegramAction,
    },

    /// The colors that terminals have from now on, also the ones that run.
    SetColors {
        dark: bool,
    },

    /// Something a UI saves, such as a window layout. → [`Reply::Value`]
    GetUi {
        key: String,
    },
    SetUi {
        key: String,
        value: Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "reply", content = "data", rename_all = "snake_case")]
pub enum Reply {
    Ok,
    Error(String),
    Snapshot(Snapshot),
    Project(Project),
    Resolved {
        project: Project,
        folder: FolderId,
    },
    Session(Box<Session>),
    Text(String),
    Question(Question),
    /// `None`: not yet.
    Answer(Option<String>),
    Agent(Box<Agent>),
    Backends(Vec<BackendInfo>),
    Presets(Vec<Preset>),
    Settings(Settings),
    Prompts(Vec<PromptInfo>),
    Imported(Imported),
    Found(Found),
    Memory(Box<Memory>),
    Memories(Vec<Memory>),
    Revisions(Vec<MemoryRevision>),
    Keywords(Vec<MemoryKeywords>),
    Proposed(Proposed),
    Proposals(Vec<Proposal>),
    MemoryLog(Vec<MemoryEvent>),
    Usage(UsageReport),
    Notes(Vec<Note>),
    Messages(Vec<AgentMessage>),
    Task(Task),
    Flow(Box<Flow>),
    Ready {
        flow: Box<Flow>,
        /// The repositories whose commit message the session has to propose.
        missing: Vec<String>,
    },
    Changes {
        /// Whether the project has more than one: then the name of a file
        /// starts with the one of its repository.
        many: bool,
        repos: Vec<RepoChanges>,
        /// What could not be read.
        problem: Option<String>,
    },
    /// Those that are missing did not fit.
    Diff(Vec<DiffPart>),
    Hook(HookOutput),
    Plan(Box<Plan>),
    PlanCheck(Box<PlanCheck>),
    Cleaned(Cleaned),
    Agents(Vec<Agent>),
    Names(Vec<String>),
    Value(Option<Value>),
    TelegramPairing(TelegramPairing),
}

/// What `bcode hook` must print for Claude Code, if anything.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HookOutput {
    pub stdout: Option<Value>,
}
