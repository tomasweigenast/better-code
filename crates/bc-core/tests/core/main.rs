//! The core as its clients see it, through the socket. Claude Code and other
//! agents are scripts.
#![cfg(unix)]

mod agents;
mod awake;
#[path = "../../../bc-telegram/tests/fake/mod.rs"]
mod fake;
mod flow;
mod harness;
mod memory;
mod messages;
mod plans;
mod questions;
mod sessions;
mod settings;
mod telegram;
mod usage;
mod worktrees;
