//! The threads of the bot.

use std::sync::Arc;

use anyhow::Result;

use crate::{Config, Host, Input};

/// A bot that runs. Without it, the bot stops.
pub struct Handle {}

impl Handle {
    /// Tells it something, without waiting. False if it has stopped.
    pub fn send(&self, _input: Input) -> bool {
        false
    }
}

/// Starts a bot on threads of its own.
pub fn start(_config: Config, _host: Arc<dyn Host>) -> Result<Handle> {
    Ok(Handle {})
}
