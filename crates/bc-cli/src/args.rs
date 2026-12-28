//! What can be typed after `bcode`.

mod memory;
mod settings;

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};

use crate::input::{duration, note_id, question_id, risk_id, task_id};

pub use memory::*;
pub use settings::*;

/// Run and follow Claude Code sessions.
///
/// Sessions live in a background process, the core, that starts when needed.
/// Wherever a command takes a session, give its id, the start of its id, or
/// its exact name.
#[derive(Parser)]
#[command(name = "bcode", version, arg_required_else_help = true)]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Start a session and attach to it
    Run(Run),
    /// List the running sessions
    Ls {
        /// Also the sessions that ended
        #[arg(short, long)]
        all: bool,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show a session in this terminal; Ctrl-] leaves it running and detaches
    Attach {
        session: String,
    },
    /// Type text into a session, followed by Enter
    Send {
        session: String,
        /// The text, or - to read it from the standard input
        text: String,
        /// Don't press Enter after the text
        #[arg(long)]
        no_enter: bool,
    },
    /// Print what is on a session's screen
    Read {
        session: String,
        /// Also up to this many lines above the screen
        #[arg(long, value_name = "LINES", default_value_t = 0)]
        history: usize,
    },
    /// End a session's process; it can be resumed later
    Kill {
        session: String,
    },
    /// Name a session, or remove its name
    Rename {
        session: String,
        name: Option<String>,
    },
    /// Run an ended session again and attach to it; claude continues its conversation
    Resume {
        session: String,
        /// Don't attach
        #[arg(short, long)]
        detach: bool,
    },
    /// Forget a session that ended
    Rm {
        session: String,
    },
    /// Ask the user something and print the answer
    ///
    /// Only the answer goes to the standard output. Without one in time, it
    /// exits with code 3 and says how to go on waiting: the question stays.
    Ask(Ask),
    /// Answer a question that somebody asked with `bcode ask`
    Answer {
        /// The question, e.g. q12
        #[arg(value_parser = question_id)]
        question: i64,
        /// Numbers of options (2 or 1,3), or any text; - reads it from the standard input
        #[arg(required = true, value_name = "ANSWER")]
        text: Vec<String>,
    },
    /// List the questions that wait for an answer
    Questions {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Close a question without an answer; whoever asked is told so
    Dismiss {
        /// The question, e.g. q12
        #[arg(value_parser = question_id)]
        question: i64,
    },
    /// Write to an agent that this session delegated to, or from one to its session
    ///
    /// Nobody has to look for messages: they reach a session by themselves, and
    /// also an agent of Claude.
    #[command(subcommand)]
    Message(Message),
    /// Leave and read short notes for the other agents of the project
    #[command(subcommand)]
    Note(Note),
    /// Say whether a criterion of your stage is met, and on what you based it
    ///
    /// Only the review of a stage can say it. A criterion that is not met is a risk.
    Criterion {
        /// The number of the criterion, as the prompt lists them, from 1
        number: usize,
        verdict: Judgment,
        /// On what you based it, in one line, or - to read it from the standard input
        #[arg(required = true)]
        basis: Vec<String>,
    },
    /// Leave the verdict of a check as a note
    Result {
        verdict: Verdict,
        /// What was checked, in one line
        #[arg(required = true)]
        summary: Vec<String>,
        /// Project (name or id); by default, the one of the session or the directory
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Give some work to a headless agent and print its answer
    ///
    /// Only the answer goes to the standard output. The agent goes on if this
    /// command is interrupted or its time is over: then it exits with code 3 and
    /// says how to go on waiting. If the agent fails, it exits with code 1.
    Delegate(Delegate),
    /// Follow and control the agents that got some work
    ///
    /// Give the id of the agent or the start of its id.
    #[command(subcommand)]
    Agents(Agents),
    /// Manage the programs that run agents, besides claude
    #[command(subcommand)]
    Backends(Backends),
    /// See and change the tasks that wait for a session
    Queue(Queue),
    /// Follow tasks from their start to their commits, and decide about them
    #[command(visible_alias = "wf")]
    Workflow(Workflow),
    /// Split some work in stages that run by themselves and end up together
    ///
    /// Each stage works on a branch of its own, away from the user's, and
    /// several can run at the same time. When all are done, their work is put
    /// together in every repository, or in none. Give a plan by its id or the
    /// start of it.
    Plan(Plan),
    /// See what changed in the project: the files, or the changes of some of them
    ///
    /// Made for agents. It shows as many files as they can read at once, and
    /// the long ones in parts: it says how to see the rest.
    Diff {
        /// Files as `bcode diff` lists them; without any, the list
        files: Vec<String>,
        /// Go on with a long file, or a long list
        #[arg(long, value_name = "N")]
        part: Option<usize>,
    },
    /// Say that the task of this session is done; the checks start when its turn ends
    Ready {
        /// What was done, in a few lines; without it or with -, the standard input
        #[arg(allow_hyphen_values = true)]
        summary: Vec<String>,
        /// What a human has to look at to review it: 3 to 5 short points, at most 600
        /// characters, and before the summary; - reads them from the standard input
        #[arg(long, value_name = "POINTS", allow_hyphen_values = true)]
        review: Option<String>,
    },
    /// Say what happens with the checks of this session's work: while they run and the user
    /// writes to it, or when the user leaves it to the agent
    #[command(subcommand)]
    Checks(SessionChecks),
    /// Propose the message of a commit, which the user approves
    Propose {
        /// The repository; it can be missing if only one has changes
        #[arg(long, value_name = "NAME")]
        repo: Option<String>,
        /// The whole message; without it or with -, the standard input
        message: Vec<String>,
    },
    /// See and change how a project wants its work: checks, commits, limits
    Config(Config),
    /// See and change what better-code remembers of each project
    Memory(Memory),
    Usage(Usage),
    /// Manage projects and their folders
    #[command(subcommand)]
    Project(Project),
    /// Run the core in this process, or control the one that is running
    Core {
        #[command(subcommand)]
        command: Option<Core>,
    },
    /// Report a Claude Code hook (run by Claude Code)
    #[command(hide = true)]
    Hook {
        event: String,
    },
    /// Report and print the status line (run by Claude Code)
    #[command(hide = true)]
    Statusline,
}

#[derive(clap::Args)]
pub struct Run {
    /// Where to start it
    #[arg(default_value = ".")]
    pub dir: PathBuf,
    /// Name of the session
    #[arg(short, long)]
    pub name: Option<String>,
    /// Run a shell, or the command after --, instead of claude
    #[arg(long)]
    pub shell: bool,
    /// Project (name or id) to start it in; needed if the directory is in several
    #[arg(short, long)]
    pub project: Option<String>,
    /// Don't attach
    #[arg(short, long)]
    pub detach: bool,
    /// Arguments for claude; with --shell, the command to run
    #[arg(last = true)]
    pub args: Vec<String>,
}

#[derive(clap::Args)]
pub struct Ask {
    /// The question, in Markdown; without it or with -, the standard input
    pub text: Vec<String>,
    /// An option to choose; give it once for each
    #[arg(short, long = "option", value_name = "OPTION")]
    pub options: Vec<String>,
    /// Only one option can be chosen (the default)
    #[arg(long, conflicts_with = "multi")]
    pub single: bool,
    /// Several options can be chosen
    #[arg(long)]
    pub multi: bool,
    /// The option you recommend: its number, from 1, or its text
    #[arg(long, value_name = "OPTION")]
    pub recommended: Option<String>,
    /// An open risk of the work that the question is about, by its id (R...);
    /// `none` if it is about something else. Needed while risks are open.
    #[arg(long = "risk", value_name = "ID|none")]
    pub risks: Vec<String>,
    /// Stop waiting after this long, e.g. 90s or 1h30m
    #[arg(long, value_parser = duration, default_value = "9m")]
    pub timeout: Duration,
    /// Go on waiting for the answer to this question instead of asking
    #[arg(
        long,
        value_name = "QUESTION",
        value_parser = question_id,
        conflicts_with_all = ["text", "options", "single", "multi", "recommended", "project"]
    )]
    pub wait: Option<i64>,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long)]
    pub project: Option<String>,
}

#[derive(Subcommand)]
pub enum Message {
    /// Send a message to an agent that is working or, from an agent, to `parent`
    Send {
        /// The id of the agent, or `parent`: the session that gave the work to this agent
        to: String,
        /// The message; without it or with -, the standard input
        text: Vec<String>,
        /// Wait for the next message and print it. Only for an agent
        #[arg(short, long)]
        wait: bool,
        /// Stop waiting after this long, with code 3, e.g. 90s or 1h30m
        #[arg(long, value_parser = duration, default_value = "9m")]
        timeout: Duration,
    },
    /// Wait for the next message and print it. Only for an agent
    Wait {
        /// Stop waiting after this long, with code 3, e.g. 90s or 1h30m
        #[arg(long, value_parser = duration, default_value = "9m")]
        timeout: Duration,
    },
    /// List the last messages received, which are read from then on
    Ls {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum Note {
    /// Leave a note and print its id
    Add {
        /// What it is about, in one line
        #[arg(required = true)]
        title: Vec<String>,
        #[arg(short, long, value_enum, default_value_t = Kind::Info)]
        kind: Kind,
        /// The details; - reads them from the standard input, which is ignored otherwise
        #[arg(short, long, allow_hyphen_values = true)]
        body: Option<String>,
        /// Project (name or id); by default, the one of the session or the directory
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Say that a risk that the checks found in your work is not real
    ///
    /// Only for whoever does the work, while it corrects what the checks found.
    /// The next review is told why, and the user sees it before they approve.
    Dismiss {
        /// The risk by its own id, e.g. R1a2b3c: not the one of its note
        #[arg(value_parser = risk_id)]
        risk: String,
        /// Why it is not real, with path:line; - reads it from the standard input
        #[arg(short, long, allow_hyphen_values = true)]
        body: String,
    },
    /// List the notes of the project, oldest first; [+] marks those with a body
    Ls {
        /// Only the notes of this kind
        #[arg(short, long, value_enum)]
        kind: Option<Filter>,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
        /// Project (name or id); by default, the one of the session or the directory
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Print a note with its body
    Get {
        /// The note, e.g. n12
        #[arg(value_parser = note_id)]
        note: i64,
        /// Project (name or id); by default, the one of the session or the directory
        #[arg(short, long)]
        project: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    Info,
    /// Something that can break
    Risk,
    /// Something small
    Nit,
    /// What the next one has to know to go on
    Handoff,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Filter {
    Info,
    Risk,
    Nit,
    Handoff,
    /// Verdicts left with `bcode result`
    Result,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Verdict {
    Ok,
    Fail,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Judgment {
    Met,
    Unmet,
}

#[derive(clap::Args)]
pub struct Delegate {
    /// review, explore, analyze, read (the files in --path), tests or implement
    pub role: String,
    /// What to do. The agent knows nothing else. By default, the standard input
    #[arg(short, long, conflicts_with = "file", allow_hyphen_values = true)]
    pub brief: Option<String>,
    /// Read the brief from a file, or from the standard input with -
    #[arg(short, long)]
    pub file: Option<PathBuf>,
    /// A file that the agent gets with the brief; give it once for each
    #[arg(long = "path", value_name = "FILE")]
    pub paths: Vec<PathBuf>,
    #[command(flatten)]
    pub choice: Choice,
    /// Print the id of the agent and don't wait for it: better-code tells the session when it ends
    #[arg(short, long)]
    pub detach: bool,
    /// Stop waiting after this long, e.g. 90s or 1h30m; the agent goes on
    #[arg(long, value_parser = duration, default_value = "9m")]
    pub timeout: Duration,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long)]
    pub project: Option<String>,
}

#[derive(clap::Args)]
pub struct Choice {
    /// What runs it: claude or one of `bcode backends ls`
    #[arg(long)]
    pub backend: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    /// How much it thinks, e.g. low, medium or high
    #[arg(long)]
    pub effort: Option<String>,
}

#[derive(Subcommand)]
pub enum Agents {
    /// List the agents that are working
    Ls {
        /// Also the last ones that ended
        #[arg(short, long)]
        all: bool,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Wait for an agent and print its answer, as `bcode delegate` does
    Wait {
        agent: String,
        /// Stop waiting after this long, e.g. 90s or 1h30m; the agent goes on
        #[arg(long, value_parser = duration, default_value = "9m")]
        timeout: Duration,
    },
    /// Print what an agent did
    Log {
        agent: String,
        /// Go on until its work is over
        #[arg(short, long)]
        follow: bool,
    },
    /// Stop an agent
    Stop { agent: String },
    /// Show the commands that an agent left running in the background
    Commands { agent: String },
    /// Stop a command of an agent, also one in the background, and not the agent: it sees it fail and goes on
    StopCommand {
        agent: String,
        /// The one to stop, as `bcode agents commands` lists it; not needed if only one runs
        command: Option<String>,
    },
    /// Hand the work of an agent over to another one, under the same id
    #[command(group = clap::ArgGroup::new("choice").args(["backend", "model", "effort"]).multiple(true).required(true))]
    Switch {
        agent: String,
        #[command(flatten)]
        choice: Choice,
    },
    /// Forget an agent whose work is over
    Rm { agent: String },
}

#[derive(Subcommand)]
pub enum Backends {
    /// List what can run agents
    Ls {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Add or change a backend
    ///
    /// Its spec is JSON in the standard input. Without one, it is the preset
    /// with the same name.
    Add {
        name: String,
        /// Use this preset; the standard input is ignored
        #[arg(long)]
        preset: Option<String>,
    },
    /// Remove a backend
    Rm { name: String },
    /// Print the spec of a backend as JSON, as `bcode backends add` takes it
    Show { name: String },
    /// Print the ones that are ready to add, as JSON
    Presets,
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Queue {
    #[command(subcommand)]
    pub command: Option<QueueCommand>,
    #[command(flatten)]
    pub list: List,
}

/// What to list, and how.
#[derive(clap::Args)]
pub struct List {
    /// Print them as JSON
    #[arg(long)]
    pub json: bool,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long)]
    pub project: Option<String>,
}

/// Tasks are given by their id, e.g. t12.
#[derive(Subcommand)]
pub enum QueueCommand {
    /// List the tasks in order (the default); [+] marks those with more lines
    Ls(List),
    /// Put a task at the end and print its id
    Add {
        /// What to do; without it or with -, the standard input
        text: Vec<String>,
        /// Only this session takes it; by default, the first one that is free
        #[arg(short, long)]
        session: Option<String>,
        /// Project (name or id); by default, the one of the session or the directory
        #[arg(short, long)]
        project: Option<String>,
    },
    /// Change a task; what is not given stays as it is
    Edit {
        #[arg(value_parser = task_id)]
        task: i64,
        /// The new text, or - to read it from the standard input
        text: Vec<String>,
        /// Only this session takes it
        #[arg(short, long)]
        session: Option<String>,
        /// Any session can take it
        #[arg(long, conflicts_with = "session")]
        any: bool,
    },
    /// Put a task in another position; 1 is the first
    Move {
        #[arg(value_parser = task_id)]
        task: i64,
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        position: u32,
    },
    /// Remove tasks
    Rm {
        #[arg(required = true, value_name = "TASK", value_parser = task_id)]
        tasks: Vec<i64>,
    },
}

#[derive(clap::Args)]
pub struct Workflow {
    #[command(subcommand)]
    pub command: WorkflowCommand,
    /// Project (name or id) where to look if no session is given; by default, the one of the session or the directory
    #[arg(short, long, global = true)]
    pub project: Option<String>,
}

/// Without a session, it is the only one of the project that waits for that.
/// The stage of a plan is given as <plan>/<stage>; see also `bcode plan`.
#[derive(Subcommand)]
pub enum WorkflowCommand {
    /// Give a session some work; by default, the next task of the queue
    Start {
        /// By default this one, or the only one that runs claude in the project
        #[arg(short, long)]
        session: Option<String>,
        /// A task of the queue, e.g. t12
        #[arg(short, long, value_parser = task_id, group = "work")]
        task: Option<i64>,
        /// A task that is not in the queue, or - to read it from the standard input
        #[arg(long, group = "work", allow_hyphen_values = true)]
        text: Option<String>,
        /// Only check what already changed
        #[arg(long, group = "work")]
        checks: bool,
    },
    /// Show how the tasks go; by default, all the ones of the project
    Status {
        session: Option<String>,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print the changes that wait for approval, as a patch
    Diff {
        session: Option<String>,
        /// Only the ones of this repository
        #[arg(long, value_name = "NAME")]
        repo: Option<String>,
    },
    /// Run the checks for a session that stopped without saying that it finished, or that
    /// changed something after it had finished
    ///
    /// Of work that waits for your approval because a check could not run, it runs that one again. The
    /// others stay, unless the files changed since.
    Check {
        session: Option<String>,
        /// Let the agent decide whether they run, if it had finished
        #[arg(long)]
        agent: bool,
    },
    /// Go on without the checks for a session that waits for that decision
    Skip { session: Option<String> },
    /// Commit the changes and go on with the next task
    ///
    /// Shows what it is going to commit and asks before. Files that already had
    /// the same changes before the task are left out.
    Approve(Approve),
    /// Send the work back to the session
    Reject {
        /// The session, what it has to correct, or both; - reads the last one from the standard input
        #[arg(value_name = "SESSION|FEEDBACK")]
        words: Vec<String>,
    },
    /// Forget the task of a session; the session and the files stay as they are
    Stop { session: Option<String> },
}

#[derive(clap::Args)]
pub struct Approve {
    pub session: Option<String>,
    #[command(flatten)]
    pub options: ApproveOptions,
}

/// What is committed, if it is not just what is proposed.
#[derive(clap::Args)]
pub struct ApproveOptions {
    /// Use this message, in all the repositories, instead of the proposed ones; - reads the standard input
    #[arg(short, long, allow_hyphen_values = true)]
    pub message: Option<String>,
    /// Commit only in this repository; give it once for each
    #[arg(long = "repo", value_name = "NAME")]
    pub repos: Vec<String>,
    /// Don't commit this file, given as `bcode workflow status` shows it; give it once for each
    #[arg(long, value_name = "PATH")]
    pub leave_out: Vec<String>,
    /// Commit also the files that are as they were before the task
    #[arg(long)]
    pub include_before: bool,
    /// Don't ask for confirmation
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(clap::Args)]
pub struct Plan {
    #[command(subcommand)]
    pub command: PlanCommand,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long, global = true)]
    pub project: Option<String>,
}

#[derive(Subcommand)]
pub enum PlanCommand {
    /// Save the plan.yml of a plan, given in the standard input, and check it
    ///
    /// It is saved even if something in it is wrong. better-code keeps it, outside of
    /// the repositories.
    New {
        name: String,
        /// Read it from a file instead
        #[arg(short, long)]
        file: Option<PathBuf>,
    },
    /// Save a file that a plan mentions, given in the standard input
    Put {
        name: String,
        /// What the plan calls it, without directories
        file: String,
    },
    /// Print a saved file of a plan; by default, its plan.yml
    Show {
        name: String,
        file: Option<String>,
        /// List the files instead
        #[arg(short, long, conflicts_with = "file")]
        list: bool,
    },
    /// Print the directory with the saved files of a plan
    Path { name: String },
    /// Show the acceptance criteria of all the stages in one sheet, or change them with the sheet of the standard input
    ///
    /// The sheet has a `## <stage>` line for each task stage, and a `- <criterion>` line for each of its
    /// criteria. The changes are all made or none, and only in the stages that have not started.
    Criteria {
        plan: String,
        /// Save the sheet of the standard input, instead of printing it
        #[arg(long)]
        set: bool,
    },
    /// Check a plan and show how it would run
    Validate {
        /// The name of a saved plan, or the path of a plan.yml
        #[arg(value_name = "NAME|FILE")]
        plan: String,
    },
    /// Hand a plan over, to be started; it replaces one with its name that has not started
    Submit {
        /// The name of a saved plan, or the path of a plan.yml
        #[arg(value_name = "NAME|FILE")]
        plan: String,
        /// Start it right away
        #[arg(long)]
        start: bool,
    },
    /// Start a plan, or go on with one that was cancelled
    Start { plan: String },
    /// List the plans of the project
    Ls {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show how a plan goes, stage by stage
    Status {
        plan: String,
        /// Print it as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print what the agents of a stage did
    Logs {
        plan: String,
        /// The stage, or `end` for when the stages are put together
        stage: String,
        /// Go on until the stage is over, also with the agents that start later
        #[arg(short, long)]
        follow: bool,
    },
    /// Commit the work of a stage, and go on
    ///
    /// Shows what it is going to commit and asks before.
    Approve {
        plan: String,
        stage: String,
        #[command(flatten)]
        options: ApproveOptions,
    },
    /// Send the work of a stage back to whoever did it
    Reject {
        plan: String,
        stage: String,
        /// What has to be corrected, or - to read it from the standard input
        feedback: Vec<String>,
    },
    /// Answer the question that a stage waits for
    Answer {
        plan: String,
        /// The stage, or `end` for when the stages are put together
        stage: String,
        /// Numbers of options (2 or 1,3), or any text; - reads it from the standard input
        #[arg(required = true, value_name = "ANSWER")]
        text: Vec<String>,
    },
    /// Try a stage again, or what failed when the stages were put together
    Retry { plan: String, stage: Option<String> },
    /// Stop a plan, or only one of its stages; its files stay as they are
    Cancel { plan: String, stage: Option<String> },
    /// Have another agent do a stage, or go on with it
    ///
    /// What is not given stays as it is.
    #[command(group = clap::ArgGroup::new("change")
        .args(["backend", "model", "effort", "executor"])
        .multiple(true)
        .required(true))]
    Switch {
        plan: String,
        stage: String,
        #[command(flatten)]
        choice: Choice,
        #[arg(long, value_enum)]
        executor: Option<ExecutorKind>,
    },
    /// Remove the worktrees and the branches of the stages
    ///
    /// Work that is nowhere else stays, and it says where. The branches that
    /// got the work of the plan, or its PR, always stay.
    Clean {
        plan: String,
        /// Remove also the work that is nowhere else; it prints how to get its commits back
        #[arg(long)]
        force: bool,
    },
    /// Forget a plan and its files, after cleaning it
    Rm {
        plan: String,
        /// Remove also the work that is nowhere else; it prints how to get its commits back
        #[arg(long)]
        force: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ExecutorKind {
    /// Claude in a terminal
    Session,
    /// An agent of any backend
    Headless,
}

#[derive(clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Config {
    #[command(subcommand)]
    pub command: Option<ConfigCommand>,
    /// Print it as JSON
    #[arg(long)]
    pub json: bool,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long, global = true)]
    pub project: Option<String>,
}

#[derive(Subcommand)]
pub enum ConfigCommand {
    #[command(flatten)]
    Project(ProjectSettings),
    /// See and change the settings that are for all projects
    General {
        #[command(subcommand)]
        command: Option<General>,
    },
    /// See and change what agents are told
    Prompts {
        #[command(subcommand)]
        command: Option<Prompts>,
    },
    /// Write all the settings, backends and prompts as YAML
    ///
    /// The values of the environment of the backends are in it: look for keys
    /// before you share it.
    Export(Export),
    /// Apply what `bcode config export` wrote; - reads the standard input
    ///
    /// Each part of the file takes the place of what there is. If something in
    /// it is wrong, nothing changes.
    Import { file: PathBuf },
}

#[derive(Subcommand)]
pub enum ProjectSettings {
    /// Show the settings (the default)
    Show {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Change a setting
    Set {
        key: Key,
        /// on or off, a number, a name, or JSON for the checks; - reads the standard input
        value: String,
    },
    /// Put a setting, or all of them, back to its default
    Reset {
        key: Option<Key>,
        /// Don't ask for confirmation to reset all
        #[arg(short, long)]
        yes: bool,
    },
    /// See and change the agents that check the work of a session
    Checks {
        #[command(subcommand)]
        command: Option<Checks>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Key {
    /// Times that the checks can send the work back
    MaxRounds,
    /// Go on without asking if nothing was found
    AutoApprove,
    /// Commit after the approval
    Commit,
    /// Clear the conversation after the commit
    Clear,
    /// Take the next task of the queue
    Next,
    /// Who proposes the commit messages: agent, session (the one that did the work) or user
    Messages,
    /// The program of the agent that proposes them, or default
    MessagesBackend,
    /// The model of that agent, or default
    MessagesModel,
    /// The effort of that agent, or default
    MessagesEffort,
    /// Refuse commits that name better-code or an AI
    Guard,
    /// Files with more lines are not read whole, or off
    ReadGuard,
    /// Compact the session above this percentage of its context, or off
    CompactAbove,
    /// The checks, as JSON; `bcode config checks` is easier
    Checks,
}

#[derive(Subcommand)]
pub enum SessionChecks {
    /// Run all of them, from the start, when the turn ends
    Run,
    /// Let the ones that run go on, whatever changed until now
    Keep,
    /// Go to the user's approval without them
    Skip {
        /// Why they are not needed, which the user sees; without it or with -, the standard input
        why: Vec<String>,
    },
}

/// Groups run one after the other; the checks of a group, at the same time.
#[derive(Subcommand)]
pub enum Checks {
    /// List the checks and their groups (the default)
    Ls,
    /// Add a check; by default, in a group of its own at the end
    Add {
        name: String,
        /// By default, the one with that name, or custom
        #[arg(short, long, value_enum)]
        kind: Option<CheckKind>,
        /// What a custom check does, or - to read it from the standard input
        #[arg(long, allow_hyphen_values = true)]
        prompt: Option<String>,
        /// A custom check can change files
        #[arg(long)]
        edits: bool,
        #[command(flatten)]
        spot: Spot,
        #[command(flatten)]
        choice: Choice,
    },
    /// Change a check; what is not given stays as it is
    ///
    /// An empty --backend, --model or --effort goes back to the default.
    #[command(group = clap::ArgGroup::new("change")
        .args(["rename", "kind", "prompt", "edits", "no_edits", "backend", "model", "effort"])
        .multiple(true)
        .required(true))]
    Edit {
        name: String,
        /// Its new name
        #[arg(long, value_name = "NAME")]
        rename: Option<String>,
        #[arg(short, long, value_enum)]
        kind: Option<CheckKind>,
        /// What a custom check does, or - to read it from the standard input
        #[arg(long, allow_hyphen_values = true)]
        prompt: Option<String>,
        /// A custom check can change files
        #[arg(long)]
        edits: bool,
        /// It can't change files
        #[arg(long, conflicts_with = "edits")]
        no_edits: bool,
        #[command(flatten)]
        choice: Choice,
    },
    /// Put a check in another place; by default, in a group of its own at the end
    Move {
        name: String,
        #[command(flatten)]
        spot: Spot,
    },
    /// Remove a check
    Rm { name: String },
}

/// Where a check goes.
#[derive(clap::Args)]
pub struct Spot {
    /// In the group of this check
    #[arg(long, value_name = "CHECK", conflicts_with = "before")]
    pub with: Option<String>,
    /// In a group of its own, before the one of this check
    #[arg(long, value_name = "CHECK")]
    pub before: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum CheckKind {
    /// Reviews the changes
    Review,
    /// Writes and runs tests
    Tests,
    /// Does what its prompt says
    Custom,
}

/// Projects are given by name or id, folders by alias or path.
#[derive(Subcommand)]
pub enum Project {
    /// List the projects and their folders
    Ls {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Create a project; the first folder is the primary one
    New {
        name: String,
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
    },
    /// Rename a project
    Rename { project: String, name: String },
    /// Forget a project and its sessions; its directories are not touched
    Rm {
        project: String,
        /// Don't ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Add a folder to a project
    Add {
        project: String,
        dir: PathBuf,
        /// What to call the folder; by default, the name of the directory
        #[arg(long)]
        alias: Option<String>,
    },
    /// Remove a folder from a project; the directory is not touched
    Remove { project: String, folder: String },
    /// Make a folder the primary one of its project
    Primary { project: String, folder: String },
}

#[derive(Subcommand)]
pub enum Core {
    /// Ends the agents of a core that was killed
    #[command(hide = true)]
    Guard,
    /// Show the running core; fails if there is none
    Status,
    /// Stop the core; refused while sessions or agents run
    Stop {
        /// Stop it even so; sessions can be resumed later, the work of agents is lost
        #[arg(long)]
        force: bool,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_definition_is_valid() {
        Args::command().debug_assert();
    }

    #[test]
    fn run_separates_the_arguments_of_the_program() {
        let args = Args::try_parse_from(["bcode", "run", "--shell", "--", "ls", "--all"]).unwrap();
        let Command::Run(run) = args.command else { panic!() };
        assert_eq!(run.dir, PathBuf::from("."));
        assert_eq!(run.args, ["ls", "--all"]);
    }

    #[test]
    fn options_can_go_before_and_after_a_question() {
        let args = ["bcode", "ask", "--multi", "Which", "-o", "a", "ones?", "-o", "b", "--recommended", "2"];
        let Command::Ask(ask) = Args::try_parse_from(args).unwrap().command else { panic!() };
        assert_eq!(
            (ask.text, ask.options),
            (vec!["Which".into(), "ones?".into()], vec!["a".into(), "b".into()])
        );
        assert!(ask.multi && ask.timeout == Duration::from_secs(540));
    }

    #[test]
    fn impossible_combinations() {
        for args in [
            &["ask", "--single", "--multi", "x"][..],
            &["ask", "--wait", "q1", "x"],
            &["ask", "--wait", "x"],
            &["answer", "q1"],
            &["note", "add"],
            &["delegate", "review", "--brief", "x", "-f", "y"],
            &["agents", "switch", "a1"],
            &["result", "maybe", "x"],
            &["queue", "move", "t1", "0"],
            &["queue", "edit", "t1", "--session", "a", "--any"],
            &["queue", "rm"],
            &["queue", "--json", "add", "x"],
            &["workflow", "start", "--task", "t1", "--checks"],
            &["plan"],
            &["plan", "show", "m9", "a.md", "-l"],
            &["plan", "switch", "m9", "api"],
            &["plan", "switch", "m9", "api", "--executor", "nope"],
            &["plan", "answer", "m9", "api"],
            &["plan", "approve", "m9"],
            &["plan", "step", "m9", "merge", "done"],
            &["plan", "handoff", "m9"],
            &["config", "set", "nope", "1"],
            &["config", "checks", "add", "x", "--with", "a", "--before", "b"],
            &["config", "checks", "edit", "x"],
        ] {
            assert!(Args::try_parse_from([&["bcode"], args].concat()).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_help_names_the_roles_that_there_are() {
        let command = Args::command();
        let delegate = command.find_subcommand("delegate").unwrap();
        let help = delegate.get_arguments().find(|a| a.get_id() == "role").unwrap().get_help().unwrap();
        let help = help.to_string();
        let names: Vec<_> = help.split(|c: char| !c.is_alphanumeric()).collect();
        for role in bc_agents::Role::all().iter().filter(|role| !role.internal) {
            assert!(names.contains(&&*role.name), "{}", role.name);
        }
    }

    #[test]
    fn a_project_can_go_anywhere() {
        for args in [
            &["config", "-p", "x"][..],
            &["config", "set", "commit", "off", "-p", "x"],
            &["config", "checks", "rm", "a", "-p", "x"],
        ] {
            let args = Args::try_parse_from([&["bcode"], args].concat()).unwrap();
            assert!(matches!(args.command, Command::Config(c) if c.project.as_deref() == Some("x")));
        }
        let args = Args::try_parse_from(["bcode", "wf", "status", "--project", "x"]).unwrap();
        assert!(matches!(args.command, Command::Workflow(w) if w.project.as_deref() == Some("x")));
    }

    #[test]
    fn a_summary_can_be_a_list() {
        let args = Args::try_parse_from(["bcode", "ready", "- one\n- two"]).unwrap();
        assert!(matches!(args.command, Command::Ready { summary, .. } if summary == ["- one\n- two"]));
        let help = Args::try_parse_from(["bcode", "ready", "--help"]).err().unwrap();
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn a_lone_dash_is_a_text() {
        let args = Args::try_parse_from(["bcode", "send", "a", "-", "--no-enter"]).unwrap();
        assert!(matches!(args.command, Command::Send { text, no_enter: true, .. } if text == "-"));
    }
}
