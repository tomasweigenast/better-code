//! What a headless agent did, for showing it live and later.

use serde::{Deserialize, Serialize};

use crate::Millis;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub at: Millis,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum What {
    /// From better-code: a commit, a conflict, a failure.
    Note {
        text: String,
    },
    /// Another part of the work begins, such as a check.
    Phase {
        text: String,
    },
    /// What the agent was asked.
    Brief {
        role: String,
        text: String,
    },
    /// Written by the agent. Markdown.
    Text {
        text: String,
    },
    /// A tool call.
    Tool {
        /// Pairs it with its result. Empty if the backend gives none.
        id: String,
        name: String,
        /// In a few words, e.g. the command.
        summary: String,
        /// Everything the tool got: the command, the path or JSON.
        input: String,
    },
    ToolResult {
        id: String,
        output: String,
        error: bool,
    },
    /// Raw output of a backend that has no structure.
    Output {
        text: String,
    },
}
