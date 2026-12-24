//! The core as its clients see it, through the socket. Claude Code and other
//! agents are scripts.
#![cfg(unix)]

mod agents;
mod awake;
mod flow;
mod harness;
mod memory;
mod plans;
mod questions;
mod sessions;
mod settings;
mod usage;
