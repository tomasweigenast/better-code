//! The rules of better-code. Nothing here reads, writes, or waits: whoever
//! calls does, with what these functions say.

pub mod approval;
pub mod command_guard;
pub mod config;
pub mod diff;
pub mod guard;
mod machine;
pub mod memory;
pub mod otel;
mod paths;
pub mod plan;
pub mod read_guard;
pub mod redact;
pub mod remote;
pub mod settings;
pub mod waits;
pub mod write_guard;

pub use machine::{Action, Machine, Message, Outcome, Settled, judge, wants_compaction};
