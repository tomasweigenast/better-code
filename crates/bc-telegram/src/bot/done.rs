//! What comes back from Telegram and from the core, and what it changes.

use bc_proto::Millis;

use super::{BoardMem, Bot, PIN_TRIES, Pending, Route, Slot, TopicMem};
use crate::{CallError, Outcome};

impl Bot {
    pub(super) fn done(&mut self, tag: u64, result: Result<Outcome, CallError>, now: Millis) {
        let Some(slot) = self.inflight.remove(&tag) else { return };
        match result {
            Ok(outcome) => {
                self.failures = 0;
                self.succeeded(slot, outcome);
            }
            // The user deleted the message or the topic: the next pass sends it again.
            Err(CallError::Gone) => self.gone(slot, now),
            Err(CallError::Blocked) => self.blocked = true,
            Err(CallError::Failed(_)) => self.failed(slot, now),
            // Better twice than lost, except for a ring: it stays as rung.
            Err(CallError::Unknown(_)) if matches!(slot, Slot::Ring { .. }) => self.backoff(now),
            Err(CallError::Unknown(_)) => self.failed(slot, now),
            Err(CallError::Refused(_)) => self.refused(slot, now),
        }
    }

    /// A call that may work later: the whole bot waits a while, except for a
    /// pin, which only tries again a few times.
    fn failed(&mut self, slot: Slot, now: Millis) {
        match slot {
            Slot::Pin { project } => {
                if let Some(board) = self.memory.boards.get_mut(&project) {
                    board.pin_tries += 1;
                }
            }
            Slot::Ring { key } => {
                // It did not arrive, so it may ring again.
                self.memory.rung.retain(|rung| *rung != key);
                self.backoff(now);
            }
            _ => self.backoff(now),
        }
    }

    /// Telegram refuses this call for good: only this item gives up.
    fn refused(&mut self, slot: Slot, now: Millis) {
        match slot {
            Slot::Quiet | Slot::Act(_) | Slot::Ring { .. } => {}
            Slot::Topic { key, .. } => self.refused_topic(key, now),
            Slot::Board { project, hash, .. } => {
                let board = self.memory.boards.entry(project).or_default();
                board.refused = Some(hash);
            }
            Slot::Pin { project } => {
                if let Some(board) = self.memory.boards.get_mut(&project) {
                    board.pin_tries = PIN_TRIES;
                }
            }
            Slot::Card { key, hash, settle, .. } => {
                if settle {
                    self.memory.cards.remove(&key);
                } else if let Some(card) = self.memory.cards.get_mut(&key) {
                    card.refused = Some(hash);
                }
            }
            Slot::Unring { key } => {
                self.memory.rings.remove(&key);
            }
            Slot::Turn { turn, session, total, .. } => {
                // The part is skipped; the rest of the turn goes on.
                self.turn_part_sent(None, turn, &session, total);
            }
        }
    }

    fn succeeded(&mut self, slot: Slot, outcome: Outcome) {
        match slot {
            Slot::Quiet | Slot::Act(_) => {}
            Slot::Topic { key, name, icon, create } => {
                let topic: &mut TopicMem = self.topic_mut(key);
                if let (true, Outcome::Topic(id)) = (create, outcome) {
                    topic.thread = Some(id);
                }
                topic.name = name;
                topic.icon = Some(icon);
                topic.gone = 0;
            }
            Slot::Board { project, hash, send } => {
                match outcome {
                    Outcome::Message(id) if send => {
                        let board = BoardMem { message: Some(id), hash, ..BoardMem::default() };
                        self.memory.boards.insert(project, board);
                    }
                    _ => {
                        if let Some(board) = self.memory.boards.get_mut(&project) {
                            board.hash = hash;
                        }
                    }
                }
                self.topic_ok(Some(project));
            }
            Slot::Pin { project } => {
                if let Some(board) = self.memory.boards.get_mut(&project) {
                    board.pinned = true;
                }
            }
            Slot::Card { key, project, hash, send, settle } => {
                if settle {
                    self.memory.cards.remove(&key);
                } else {
                    let sent = match outcome {
                        Outcome::Message(id) if send => Some(id),
                        _ => None,
                    };
                    if let Some(id) = sent {
                        self.remember(id, Route::Card(key.clone()));
                    }
                    if let Some(card) = self.memory.cards.get_mut(&key) {
                        card.hash = hash;
                        if let Some(id) = sent {
                            card.message = Some(id);
                        }
                    }
                }
                self.topic_ok(Some(project));
            }
            Slot::Ring { key } => {
                if let Outcome::Message(id) = outcome {
                    self.memory.rings.insert(key, id);
                }
            }
            Slot::Unring { key } => {
                self.memory.rings.remove(&key);
            }
            Slot::Turn { turn, session, project, total } => {
                let message = match outcome {
                    Outcome::Message(id) => Some(id),
                    _ => None,
                };
                self.turn_part_sent(message, turn, &session, total);
                self.topic_ok(Some(project));
            }
        }
    }

    fn gone(&mut self, slot: Slot, now: Millis) {
        match slot {
            Slot::Quiet | Slot::Act(_) => {}
            Slot::Topic { key, .. } => self.lost_topic(key, now),
            Slot::Board { project, send, .. } => {
                if send {
                    self.lost_topic(Some(project), now);
                } else if let Some(board) = self.memory.boards.get_mut(&project) {
                    board.message = None;
                }
            }
            Slot::Pin { project } => {
                if let Some(board) = self.memory.boards.get_mut(&project) {
                    board.message = None;
                }
            }
            Slot::Card { key, project, send, settle, .. } => {
                if settle {
                    self.memory.cards.remove(&key);
                } else if send {
                    self.lost_topic(Some(project), now);
                } else if let Some(card) = self.memory.cards.get_mut(&key) {
                    card.message = None;
                }
            }
            Slot::Ring { key } => {
                // The ring did not arrive: it rings again once the Inbox is back.
                self.memory.rung.retain(|rung| *rung != key);
                self.lost_topic(None, now);
            }
            Slot::Unring { key } => {
                self.memory.rings.remove(&key);
            }
            Slot::Turn { project, .. } => self.lost_topic(Some(project), now),
        }
    }

    /// The core answered an action. Its error is for the user, in the topic.
    pub(super) fn acted(&mut self, tag: u64, result: Result<(), String>, out: &mut Vec<crate::Effect>) {
        let Some(Slot::Act(pending)) = self.inflight.remove(&tag) else { return };
        let Pending { thread, reply_to, card, say } = pending;
        match result {
            Ok(()) => {
                if let Some(say) = say.as_ref().and_then(|sid| self.memory.says.get_mut(sid)) {
                    say.acked = true;
                }
            }
            Err(message) => {
                if let Some(sid) = &say {
                    self.memory.says.remove(sid);
                }
                if let Some(card) = card.as_ref().and_then(|key| self.memory.cards.get_mut(key)) {
                    card.answered = None;
                }
                self.notice(out, thread, reply_to, &message);
            }
        }
    }
}
