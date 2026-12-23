//! Runs the real `bc` against a fake core.
#![cfg(unix)]

mod agents;
mod ask;
mod attach;
mod backends;
mod commands;
mod fake;
mod hook;
mod notes;
mod queue;
