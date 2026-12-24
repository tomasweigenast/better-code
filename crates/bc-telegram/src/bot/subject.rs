//! What a button is about: the state of something that the user was shown. A
//! button only carries a number; what it stands for is in the memory of the
//! bot, so a button of something that is over, or from before a restart, never
//! decides about what came after.

use bc_domain::waits::{Wait, plan};
use bc_proto::{Agent, AgentId, Flow, FlowId, Millis, PlanId, SessionId, Snapshot};
use serde::{Deserialize, Serialize};

use super::Bot;

/// The most that are kept. One that is still shown gets a new number.
const SHOWN: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Subject {
    Flow {
        id: FlowId,
        revision: u64,
    },
    Plan {
        id: PlanId,
        /// [`plan::mark`]
        mark: u64,
    },
    Agent {
        id: AgentId,
        stalled_at: Millis,
    },
    Conversation {
        session: SessionId,
        id: Option<String>,
    },
}

impl Subject {
    /// Of a wait that can be solved here.
    pub fn of(wait: &Wait) -> Option<Self> {
        Some(match wait {
            Wait::Flow(flow) => Self::Flow { id: flow.id.clone(), revision: flow.revision },
            Wait::Plan(p) => Self::Plan { id: p.id.clone(), mark: plan::mark(p) },
            Wait::Agent(agent) => Self::Agent { id: agent.id.clone(), stalled_at: agent.stalled_at? },
            Wait::Session(_) | Wait::Question(_) => return None,
        })
    }

    /// How it ended, if nobody decided it here: it may wait again, for something else.
    pub fn ended<'a>(&self, snap: &Snapshot, otherwise: &'a str) -> &'a str {
        let again = match self {
            Self::Flow { id, .. } => snap.flow(id).is_some_and(Flow::needs_user),
            Self::Plan { id, .. } => snap.plan(id).is_some_and(|p| plan::waits_since(p).is_some()),
            Self::Agent { id, .. } => snap.agent(id).is_some_and(Agent::needs_user),
            Self::Conversation { .. } => false,
        };
        if again && !self.holds(snap) { "It changed: see its new card" } else { otherwise }
    }

    /// Whether it is still as it was shown, and waits for the user.
    pub fn holds(&self, snap: &Snapshot) -> bool {
        match self {
            Self::Flow { id, revision } => {
                snap.flow(id).is_some_and(|flow| flow.needs_user() && flow.revision == *revision)
            }
            Self::Plan { id, mark } => {
                let plan = snap.plan(id).filter(|p| plan::waits_since(p).is_some());
                plan.is_some_and(|p| plan::mark(p) == *mark)
            }
            Self::Agent { id, stalled_at } => {
                let agent = snap.agent(id).filter(|agent| agent.needs_user());
                agent.is_some_and(|agent| agent.stalled_at == Some(*stalled_at))
            }
            Self::Conversation { session, id } => {
                snap.session(session).is_some_and(|s| s.running() && s.claude_id == *id)
            }
        }
    }
}

impl Bot {
    /// The number of something that is shown: the one that it has, or a new one.
    pub(super) fn show(&mut self, about: Subject, now: Millis) -> u64 {
        if let Some((id, _)) = self.memory.shown.iter().find(|(_, shown)| *shown == about) {
            return *id;
        }
        let id = self.new_id(now);
        self.memory.shown.push_back((id, about));
        while self.memory.shown.len() > SHOWN {
            self.memory.shown.pop_front();
        }
        id
    }

    pub(super) fn shown(&self, id: u64) -> Option<Subject> {
        self.memory.shown.iter().find(|(shown, _)| *shown == id).map(|(_, about)| about.clone())
    }

    /// A number that was never used, not even by a memory that was lost: it is
    /// never less than the time.
    pub(super) fn new_id(&mut self, now: Millis) -> u64 {
        self.memory.next_id = (self.memory.next_id + 1).max(now.max(0) as u64);
        self.memory.next_id
    }
}
