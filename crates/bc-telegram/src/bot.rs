//! Decides what the bot does. Without I/O.

use bc_proto::Millis;
use serde_json::Value;

use crate::{Effect, Input};

pub struct Bot {}

impl Bot {
    /// `saved` is the last [`Effect::Save`]. A damaged one is as none.
    pub fn new(_saved: Option<&Value>) -> Self {
        Self {}
    }

    /// The offset of the next message that it was not told about.
    pub fn offset(&self) -> i64 {
        0
    }

    pub fn handle(&mut self, _input: Input, _now: Millis) -> Vec<Effect> {
        vec![]
    }
}
