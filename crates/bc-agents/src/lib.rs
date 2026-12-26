//! Runs headless agents: Claude Code or another command line tool, with a role
//! and a brief. [`run`] reports what the agent does as it happens and returns
//! its answer. It blocks, so each run needs a thread; there is no other state.

mod acp;
mod ask;
mod background;
mod cancel;
mod claude;
pub mod command;
mod exec;
mod files;
mod guardian;
mod handoff;
mod permission;
mod process;
mod progress;
mod prompts;
mod registry;
mod response;
mod role;
mod run;
mod spec;
mod subagents;
mod tail;
mod transcript;
mod watch;

pub use ask::{Asked, Question, ask};
pub use background::{Background, Task};
pub use cancel::Cancel;
pub use claude::HOOKED_TOOLS;
pub use command::Stopped;
pub use files::{snapshot, with_files};
pub use guardian::{guard, start_guardian};
pub use handoff::{Handoff, Recorder, handoff, working_changes};
pub use prompts::{Prompt, Prompts};
pub use registry::{Backend, CLAUDE, Info, Registry, validate_name};
pub use role::Role;
pub use run::{Answer, Approve, Event, Hooked, OnStall, Request, RunError, Waited, run};
pub use spec::{AcpPolicy, EnvSpec, ExecSpec, Format, Input, ResponseSpec, Take, Transport, presets};
pub use transcript::plain;
pub use watch::Reason;
