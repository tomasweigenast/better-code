//! The core as its clients see it, through the socket. Claude Code and other
//! agents are scripts.
#![cfg(unix)]

mod agents;
mod harness;
mod questions;
mod sessions;
