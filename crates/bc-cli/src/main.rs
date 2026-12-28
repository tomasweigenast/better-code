//! `bcode`: the command line client, and the core itself (`bcode core`).

mod agents;
mod args;
mod ask;
#[cfg(unix)]
mod attach;
mod backends;
mod config;
mod core;
mod diff;
#[cfg(test)]
mod docs;
mod hook;
mod input;
mod memory;
mod message;
mod notes;
mod output;
mod plan;
mod projects;
mod queue;
mod sessions;
mod settings;
mod statusline;
mod usage;
mod workflow;

use std::io::Write;
use std::process::ExitCode;

use anyhow::Result;
use clap::Parser;

use args::{Args, Command};

fn main() -> ExitCode {
    match run(Args::parse().command) {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "bcode: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<ExitCode> {
    match command {
        Command::Run(args) => return sessions::run(args),
        Command::Ls { all, json } => sessions::ls(all, json)?,
        Command::Attach { session } => return sessions::attach(&session),
        Command::Send { session, text, no_enter } => sessions::send(&session, text, !no_enter)?,
        Command::Read { session, history } => sessions::read(&session, history)?,
        Command::Kill { session } => sessions::kill(&session)?,
        Command::Rename { session, name } => sessions::rename(&session, name)?,
        Command::Resume { session, detach } => return sessions::resume(&session, detach),
        Command::Rm { session } => sessions::rm(&session)?,
        Command::Ask(args) => return ask::ask(args),
        Command::Answer { question, text } => ask::answer(question, &text)?,
        Command::Questions { json } => ask::questions(json)?,
        Command::Dismiss { question } => ask::dismiss(question)?,
        Command::Note(command) => notes::run(command)?,
        Command::Criterion { number, verdict, basis } => notes::criterion(number, verdict, &basis)?,
        Command::Result { verdict, summary, project } => notes::result(verdict, &summary, project)?,
        Command::Delegate(args) => return agents::delegate(args),
        Command::Agents(command) => return agents::run(command),
        Command::Message(command) => return message::run(command),
        Command::Backends(command) => backends::run(command)?,
        Command::Queue(args) => queue::run(args)?,
        Command::Workflow(args) => workflow::run(args)?,
        Command::Plan(args) => plan::run(args)?,
        Command::Diff { files, part } => diff::run(files, part)?,
        Command::Ready { summary, review } => workflow::ready(&summary, review)?,
        Command::Checks(command) => workflow::checks(command)?,
        Command::Propose { repo, message } => workflow::propose(repo, &message)?,
        Command::Config(args) => config::run(args)?,
        Command::Memory(args) => return memory::run(args),
        Command::Usage(args) => usage::run(args)?,
        Command::Project(command) => projects::run(command)?,
        Command::Core { command } => core::run(command)?,
        Command::Hook { event } => hook::run(event),
        Command::Statusline => statusline::run(),
    }
    Ok(ExitCode::SUCCESS)
}

/// Attaching needs raw terminal modes that are only written for Unix.
#[cfg(not(unix))]
mod attach {
    pub fn attach(session: &str) -> anyhow::Result<std::process::ExitCode> {
        anyhow::bail!("attaching is not supported on Windows; open session {session} in the app")
    }
}
