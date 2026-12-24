//! What can be typed after `bcode memory` and `bcode usage`.

use std::time::Duration;

use bc_proto::MemoryKind;
use clap::{ArgGroup, Subcommand, ValueEnum};

use crate::input::{duration, memory_id, proposal_id};

#[derive(clap::Args)]
pub struct Memory {
    #[command(subcommand)]
    pub command: MemoryCommand,
    /// Project (name or id); by default, the one of the session or the directory
    #[arg(short, long, global = true)]
    pub project: Option<String>,
}

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// Whether it is on, and how much there is
    Status {
        /// Print it as JSON
        #[arg(long)]
        json: bool,
    },
    /// Turn it on, for all projects
    Enable {
        /// Don't look for memories in the work that ends
        #[arg(long)]
        no_extract: bool,
        /// Never ask a model when a search finds little
        #[arg(long)]
        no_model_search: bool,
        /// What runs both
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        model: Option<String>,
    },
    /// Turn it off, for all projects; what is saved stays
    Disable,
    /// Find memories by what they say; the last ones without a text
    Search {
        query: Vec<String>,
        #[arg(long = "type")]
        kind: Option<Kind>,
        #[arg(short = 'n', long)]
        limit: Option<usize>,
        /// Only by their words: never ask a model
        #[arg(long)]
        text: bool,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Print a memory
    Get {
        #[arg(value_parser = memory_id)]
        memory: i64,
        /// Also what it said before
        #[arg(long)]
        history: bool,
        /// Print it as JSON
        #[arg(long)]
        json: bool,
    },
    /// List the memories, the pinned ones first
    Ls {
        #[arg(long = "type")]
        kind: Option<Kind>,
        /// Only those that name files that changed since
        #[arg(long)]
        stale: bool,
        /// Only those that nobody was given, after 30 days
        #[arg(long)]
        unused: bool,
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Save a memory; its content is the standard input
    ///
    /// Only for the user: agents propose them.
    Add {
        #[command(flatten)]
        draft: Draft,
        /// Give it to everything that starts
        #[arg(long)]
        pin: bool,
    },
    /// Change a memory; the standard input is its new content, if there is one
    Edit {
        #[arg(value_parser = memory_id)]
        memory: i64,
        #[command(flatten)]
        change: DraftChange,
    },
    /// Say that a memory is still true, after its files changed
    Confirm {
        #[arg(value_parser = memory_id)]
        memory: i64,
    },
    /// Forget a memory
    Rm {
        #[arg(value_parser = memory_id)]
        memory: i64,
    },
    /// Give a memory to everything that starts
    Pin {
        #[arg(value_parser = memory_id)]
        memory: i64,
    },
    /// Give a memory only when it is relevant
    Unpin {
        #[arg(value_parser = memory_id)]
        memory: i64,
    },
    /// Propose a memory, that the user approves or not; its content is the standard input
    Propose {
        #[command(flatten)]
        draft: Draft,
    },
    /// List the proposals that wait for you
    Pending {
        /// Print them as JSON
        #[arg(long)]
        json: bool,
    },
    /// Save proposals
    #[command(group = ArgGroup::new("which").required(true).args(["proposals", "all"]))]
    Approve {
        #[arg(value_parser = proposal_id)]
        proposals: Vec<i64>,
        #[arg(long)]
        all: bool,
        /// The memory whose place it takes, if it is only one
        #[arg(long, value_parser = memory_id, conflicts_with = "all")]
        replace: Option<i64>,
    },
    /// Discard proposals
    #[command(group = ArgGroup::new("which").required(true).args(["proposals", "all"]))]
    Reject {
        #[arg(value_parser = proposal_id)]
        proposals: Vec<i64>,
        #[arg(long)]
        all: bool,
        /// Why, for the log
        #[arg(long)]
        reason: Option<String>,
    },
    /// List the memories without keywords, or have a model write them
    Keywords {
        /// Write them with the model of the memory; asks before it spends, and before it saves
        #[arg(long)]
        fill: bool,
        /// Don't ask for confirmation
        #[arg(short, long, requires = "fill")]
        yes: bool,
    },
    /// Have an agent look for memories in the files of the project
    Scan {
        /// What to look at
        #[arg(long)]
        focus: Option<String>,
        #[arg(long)]
        backend: Option<String>,
        #[arg(long)]
        model: Option<String>,
        /// Don't wait for it
        #[arg(short, long)]
        detach: bool,
    },
    /// Print what an agent that starts with this work gets
    Context { query: Vec<String> },
    /// What happened with the memory of the project, the last first
    Log {
        #[arg(short = 'n', long, default_value_t = 30)]
        limit: usize,
        /// Print it as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Args)]
pub struct Draft {
    #[arg(long = "type")]
    pub kind: Kind,
    /// What it says, in one line
    #[arg(long)]
    pub title: String,
    /// A stable key like db/engine; another memory with it takes its place
    #[arg(long)]
    pub topic: Option<String>,
    /// The folder of the project that it is about, if it is only one
    #[arg(long)]
    pub folder: Option<String>,
    /// Words that somebody would search it with and that its text doesn't have
    #[arg(long)]
    pub keywords: Option<String>,
}

#[derive(clap::Args)]
pub struct DraftChange {
    #[arg(long = "type")]
    pub kind: Option<Kind>,
    #[arg(long)]
    pub title: Option<String>,
    /// Its new key; "" for none
    #[arg(long)]
    pub topic: Option<String>,
    /// The folder that it is about; "" for all
    #[arg(long)]
    pub folder: Option<String>,
    /// The words that it is also found with; "" for none
    #[arg(long)]
    pub keywords: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Kind {
    /// What was chosen, and why
    Decision,
    /// How things are done here
    Convention,
    /// What goes wrong if you don't know it
    Gotcha,
    /// Something that is true and hard to find
    Fact,
}

impl From<Kind> for MemoryKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Decision => Self::Decision,
            Kind::Convention => Self::Convention,
            Kind::Gotcha => Self::Gotcha,
            Kind::Fact => Self::Fact,
        }
    }
}

/// See what the work cost, as Claude Code estimates it
///
/// It is not a bill. What a backend doesn't say is shown as "no data", and it
/// is not in the sums.
#[derive(clap::Args)]
pub struct Usage {
    /// What each row is
    #[arg(long, default_value = "day")]
    pub by: By,
    /// Only what was used in this time, like 7d or 12h
    #[arg(long, value_parser = days)]
    pub since: Option<Duration>,
    /// Only for this plan
    #[arg(long)]
    pub plan: Option<String>,
    /// Only for this project (name or id); by default, all
    #[arg(short, long)]
    pub project: Option<String>,
    /// Print it as JSON
    #[arg(long)]
    pub json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum By {
    Day,
    Project,
    Plan,
    Stage,
    Task,
    Session,
    Agent,
    Role,
    Model,
    /// Of better-code.
    Version,
}

/// Like [`duration`], and also days.
fn days(text: &str) -> Result<Duration, String> {
    match text.strip_suffix('d').map(str::parse::<u64>) {
        Some(Ok(days)) if days <= 3650 => Ok(Duration::from_secs(days * 86400)),
        Some(_) => Err("write it like 7d or 12h".into()),
        None => duration(text),
    }
}
