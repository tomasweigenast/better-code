//! What can be typed after `bcode config` that is not of a project.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

#[derive(Subcommand)]
pub enum General {
    /// Show them (the default)
    Show {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Change one
    Set {
        key: GeneralKey,
        /// on or off, a number, or a name
        value: String,
    },
    /// Put one back to its default
    Reset { key: GeneralKey },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum GeneralKey {
    /// Get the cost and the tokens of the sessions from Claude Code
    Telemetry,
    /// Minutes that an agent can be silent before it is stalled; 0 for ever
    AgentIdleMinutes,
    /// Days that the activity log is kept; 0 for ever
    LogDays,
    /// Days that the agents that ended are kept, with what they did; 0 for ever
    TranscriptDays,
    /// Remember things of each project
    Memory,
    /// Look for memories to propose in the work that ends
    MemoryExtract,
    /// Ask a model when a search finds little, and at the start of a task or an agent
    MemoryModelSearch,
    /// What runs both
    MemoryBackend,
    /// The model for both
    MemoryModel,
    /// Say when a newer better-code is out (the app asks GitHub once a day)
    CheckUpdates,
    /// Keep the Mac awake while something runs, if it is plugged in (macOS)
    KeepAwake,
    /// Play a short sound in the app when something new waits for you
    Sound,
    /// The editor of "Open in editor": a command, with its arguments; empty is automatic
    Editor,
    /// Open the review in a window of its own, maximized, instead of a tab
    ReviewWindow,
}

#[derive(Subcommand)]
pub enum Prompts {
    /// List them (the default)
    Ls {
        /// Print them as JSON, with their texts
        #[arg(long)]
        json: bool,
    },
    /// Print the text of one
    Show {
        key: String,
        /// The one that comes with better-code, whatever you wrote
        #[arg(long)]
        default: bool,
    },
    /// Write one in another way
    Set {
        key: String,
        /// Its text; the standard input if it is missing or -
        text: Option<String>,
    },
    /// Go back to the one that comes with better-code
    Reset { key: String },
}

#[derive(clap::Args)]
pub struct Export {
    /// Where to write it; the standard output if it is missing
    pub file: Option<PathBuf>,
}
