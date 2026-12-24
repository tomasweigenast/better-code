//! What each project remembers.

use serde::{Deserialize, Serialize};

use crate::{AgentChoice, AgentId, FolderId, Millis, PlanRef, ProjectId, SessionId, Usd};

/// Shown as `m12`.
pub type MemoryId = i64;
/// Shown as `p12`.
pub type ProposalId = i64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// What was chosen, and why.
    Decision,
    /// How things are done here.
    Convention,
    /// What goes wrong if you don't know it.
    Gotcha,
    #[default]
    Fact,
}

/// Something worth knowing in later work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: MemoryId,
    pub project: ProjectId,
    #[serde(flatten)]
    pub draft: MemoryDraft,
    /// It is in the context of everything that starts.
    pub pinned: bool,
    pub by: Provenance,
    pub created_at: Millis,
    pub updated_at: Millis,
    /// Counts from 1.
    pub revision: u32,
    /// Only in what is searched, listed or got.
    #[serde(default)]
    pub trust: Trust,
}

/// Whether a memory can still be trusted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trust {
    /// The files that it names and that are not as they were when it was last
    /// taken for true, or are gone. With the name of their folder if the
    /// project has several.
    pub changed_files: Vec<String>,
    /// How many times it was given to an agent or a session, in the last year.
    pub shown: usize,
    pub last_shown: Option<Millis>,
    /// It has been there for a while, and nobody was given it.
    pub unused: bool,
}

/// The most memories whose keywords are asked at once.
pub const KEYWORDS_BATCH: usize = 25;

/// What a memory says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryDraft {
    pub kind: MemoryKind,
    /// One line.
    pub title: String,
    pub content: String,
    /// A stable key, e.g. `db/engine`: another memory with it takes the place
    /// of the one there was.
    pub topic: Option<String>,
    /// The folder of the project that it is about, if it is only one.
    pub folder: Option<FolderId>,
    /// Words that somebody would search it with and that its text does not
    /// have. Only the search reads them. Empty if there are none.
    pub keywords: String,
}

/// What changes in a memory or a proposal; the rest stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryEdit {
    pub kind: Option<MemoryKind>,
    pub title: Option<String>,
    pub content: Option<String>,
    /// Empty removes it.
    pub topic: Option<String>,
    /// 0 for all of the project.
    pub folder: Option<FolderId>,
    /// Empty removes them.
    pub keywords: Option<String>,
}

/// Where a memory comes from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Provenance {
    /// "you", or whoever proposed it, e.g. "review (codex)".
    pub author: String,
    pub source: MemorySource,
    pub session: Option<SessionId>,
    pub agent: Option<AgentId>,
    pub plan: Option<PlanRef>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    #[default]
    User,
    /// An agent proposed it while it worked.
    Proposal,
    /// It was found in work that had ended.
    Extraction,
    /// It was found in the files of the project.
    Scan,
}

/// A memory that somebody proposed: the user approves it, or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: ProposalId,
    pub project: ProjectId,
    #[serde(flatten)]
    pub draft: MemoryDraft,
    pub by: Provenance,
    pub at: Millis,
    /// The saved memories that say something about the same, the closest
    /// first. The one with its topic, that it will change, is the first.
    #[serde(default)]
    pub similar: Vec<Memory>,
}

/// What a memory said, from a moment on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRevision {
    /// The memory that said it, if it is one that this one replaced.
    #[serde(default)]
    pub replaced: Option<MemoryId>,
    /// Counts from 1.
    pub revision: u32,
    #[serde(flatten)]
    pub draft: MemoryDraft,
    pub author: String,
    pub at: Millis,
}

/// The keywords for a memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryKeywords {
    pub memory: MemoryId,
    pub keywords: String,
}

/// How the memories of a search were chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMethod {
    /// By their words.
    #[default]
    Text,
    /// A model read them.
    Model,
    /// There was no query: the last ones.
    Recent,
}

/// Best first. Nothing is an answer too: nothing is relevant.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub memories: Vec<Memory>,
    pub method: SearchMethod,
    /// What went wrong, if the model could not help.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proposed {
    New(Box<Proposal>),
    /// Why it was not needed, e.g. "it is already saved as m3".
    Known(String),
}

/// Something that happened with the memory of a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvent {
    pub at: Millis,
    /// e.g. "saved", "recalled", "proposed", "extracting".
    pub what: String,
    /// Who, and the query or the title.
    pub who: String,
    pub text: String,
    /// How many memories it found or took, if it was a search.
    pub count: Option<usize>,
    pub method: Option<SearchMethod>,
    pub note: Option<String>,
    pub cost: Option<Usd>,
    pub millis: Option<u64>,
}

/// The memory of a project, for the lists. One that has nothing is missing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMemory {
    pub project: ProjectId,
    pub memories: usize,
    /// How many proposals wait for the user.
    pub pending: usize,
    /// Changes whenever something in it does.
    pub revision: u64,
}

/// What [`crate::Request::Memory`] does. Whoever asks can be an agent, except
/// for what is only for the user.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum MemoryAction {
    /// The last ones without a query. → [`crate::Reply::Found`]
    Search {
        #[serde(default)]
        query: String,
        #[serde(default)]
        kind: Option<MemoryKind>,
        /// 5 if missing.
        #[serde(default)]
        limit: Option<usize>,
        /// Never asks a model.
        #[serde(default)]
        text_only: bool,
    },
    /// → [`crate::Reply::Memory`]
    Get { memory: MemoryId },
    /// The pinned ones first, then the last ones changed.
    /// → [`crate::Reply::Memories`]
    List {
        #[serde(default)]
        kind: Option<MemoryKind>,
    },
    /// Only for the user. One with the same topic changes instead.
    /// → [`crate::Reply::Memory`]
    Add {
        draft: MemoryDraft,
        #[serde(default)]
        pinned: bool,
    },
    /// Only for the user. → [`crate::Reply::Memory`]
    Edit { memory: MemoryId, edit: MemoryEdit },
    /// Only for the user. → [`crate::Reply::Memory`]
    Pin { memory: MemoryId, pinned: bool },
    /// Only for the user. It is still true: its files are noted as they are now.
    /// → [`crate::Reply::Memory`]
    Confirm { memory: MemoryId },
    /// Only for the user.
    Remove { memory: MemoryId },
    /// Oldest first, with what the ones that it replaced said.
    /// → [`crate::Reply::Revisions`]
    History { memory: MemoryId },
    /// → [`crate::Reply::Proposed`]
    Propose { draft: MemoryDraft },
    /// Those that wait, oldest first. → [`crate::Reply::Proposals`]
    Pending,
    /// Only for the user. → [`crate::Reply::Proposals`], with the one.
    EditProposal { proposal: ProposalId, edit: MemoryEdit },
    /// Only for the user. All that wait if empty. One that was approved before
    /// stays so. → [`crate::Reply::Memories`]
    Approve {
        proposals: Vec<ProposalId>,
        /// The memory whose place it takes: only with one proposal.
        #[serde(default)]
        replace: Option<MemoryId>,
    },
    /// Only for the user. All that wait if empty.
    Reject {
        proposals: Vec<ProposalId>,
        #[serde(default)]
        reason: String,
    },
    /// What an agent that starts with this work would get, or nothing.
    /// → [`crate::Reply::Text`]
    Context {
        #[serde(default)]
        query: String,
    },
    /// Only for the user. A model writes keywords for memories, at most
    /// [`KEYWORDS_BATCH`]. Nothing is saved. → [`crate::Reply::Keywords`]
    SuggestKeywords { memories: Vec<MemoryId> },
    /// Only for the user. Those that have some already stay as they are.
    /// → [`crate::Reply::Memories`], with the ones that changed.
    FillKeywords { keywords: Vec<MemoryKeywords> },
    /// Newest first. → [`crate::Reply::MemoryLog`]
    Log { limit: usize },
    /// Only for the user. An agent looks for memories in the files of the
    /// project, and proposes them. → [`crate::Reply::Agent`]
    Scan {
        #[serde(default)]
        focus: String,
        #[serde(default)]
        choice: AgentChoice,
    },
}
