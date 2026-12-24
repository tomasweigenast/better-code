//! What comes back from Telegram and from the core, and what it changes.

use bc_proto::{Millis, Snapshot};

use super::board::screen_buttons;
use super::route::plain;
use super::{BoardMem, Bot, PIN_TRIES, Route, ScreenTo, Slot, TopicMem};
use crate::{Call, CallError, Effect, Got, Outcome, render};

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
            Slot::Said { lost, .. } => {
                self.later.extend(lost);
                self.backoff(now);
            }
            _ => self.backoff(now),
        }
    }

    /// Telegram refuses this call for good: only this item gives up.
    fn refused(&mut self, slot: Slot, now: Millis) {
        match slot {
            Slot::Quiet | Slot::Act(_) | Slot::Ring { .. } => {}
            Slot::Said { lost, .. } => self.later.extend(lost),
            // Nothing is decided about what could not be shown.
            Slot::Ask { id, .. } => {
                self.memory.asks.remove(&id);
            }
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
            Slot::Said { route, .. } => {
                if let Outcome::Message(id) = outcome {
                    self.remember(id, route);
                }
            }
            Slot::Ask { id, over: true, .. } => {
                self.memory.asks.remove(&id);
            }
            Slot::Ask { id, part, project, hash, .. } => {
                if let Outcome::Message(message) = outcome {
                    self.remember(message, Route::Ask { id, part });
                }
                if let Some(part) = self.memory.asks.get_mut(&id).and_then(|ask| ask.parts.get_mut(part)) {
                    part.hash = hash;
                    if let Outcome::Message(message) = outcome {
                        part.message = Some(message);
                    }
                }
                self.topic_ok(Some(project));
            }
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
            Slot::Quiet | Slot::Act(_) | Slot::Said { .. } => {}
            // The user deleted it, which is an answer: they can press the button of the card again.
            Slot::Ask { id, .. } => {
                self.memory.asks.remove(&id);
            }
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
    pub(super) fn acted(
        &mut self,
        tag: u64,
        result: Result<Got, String>,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Some(Slot::Act(pending)) = self.inflight.remove(&tag) else { return };
        let got = match result {
            Ok(got) => got,
            Err(message) => {
                if let Some(sid) = &pending.say {
                    self.memory.says.remove(sid);
                }
                if let Some(card) = pending.card.as_ref().and_then(|key| self.memory.cards.get_mut(key)) {
                    card.answered = None;
                }
                if let Some(ask) = pending.ask.and_then(|id| self.memory.asks.get_mut(&id)) {
                    ask.answered = None;
                }
                return self.notice(out, pending.thread, pending.reply_to, &message);
            }
        };
        // What changes in the core may come a little after this, and it may have
        // taken long: it stays answered from now.
        let card = pending.card.as_ref().and_then(|key| self.memory.cards.get_mut(key));
        if let Some((_, at)) = card.and_then(|card| card.answered.as_mut()) {
            *at = now;
        }
        let ask = pending.ask.and_then(|id| self.memory.asks.get_mut(&id));
        if let Some((_, at)) = ask.and_then(|ask| ask.answered.as_mut()) {
            *at = now;
        }
        if let Some(say) = pending.say.as_ref().and_then(|sid| self.memory.says.get_mut(sid)) {
            say.acked = true;
        }
        if let Some((session, doing)) = pending.command {
            self.doing.insert(session, doing);
        }
        match got {
            Got::Ok => {}
            Got::Screen(text) => {
                if let Some(to) = pending.screen {
                    self.send_screen(to, pending.thread, &text, snap, out);
                }
            }
            Got::Diff(patches) => {
                if let Some((key, title)) = pending.diff {
                    self.send_diff(&key, &title, pending.thread, patches, out);
                }
            }
            Got::Backends(names) => {
                if let Some(about) = pending.hand_over {
                    self.ask_backend(about, names, snap, now);
                }
            }
        }
    }

    fn send_screen(
        &mut self,
        to: ScreenTo,
        thread: Option<i64>,
        text: &str,
        snap: &Snapshot,
        out: &mut Vec<Effect>,
    ) {
        let Some(session) = snap.session(&to.session) else { return };
        let html = render::screen(to.said.as_deref(), &render::label(session), text);
        let buttons = vec![screen_buttons(session, true)];
        let call = match to.edit {
            Some(message) => Call::Edit { message, html, buttons },
            None => Call::Send { topic: thread, reply_to: None, html, buttons, silent: true },
        };
        let lost = Some((thread, "The screen could not be sent.".to_owned()));
        self.call(out, call, Slot::Said { route: Route::Session(to.session), lost });
    }

    /// The beginning of the changes, and a file for each repository with all of them.
    fn send_diff(
        &mut self,
        key: &str,
        title: &str,
        thread: Option<i64>,
        patches: Vec<(String, String)>,
        out: &mut Vec<Effect>,
    ) {
        let route = Route::Card(key.to_owned());
        let html = render::diff(title, &patches);
        let call = Call::Send { topic: thread, reply_to: None, html, buttons: vec![], silent: true };
        let lost = Some((thread, "The beginning of the changes could not be sent.".to_owned()));
        self.call(out, call, Slot::Said { route: route.clone(), lost });
        for (repo, text) in patches.into_iter().filter(|(_, patch)| !patch.trim().is_empty()) {
            let lost = format!("The file with the changes of **{}** could not be sent.", plain(&repo));
            let call = Call::Document { topic: thread, name: format!("{repo}.diff"), text };
            self.call(out, call, Slot::Said { route: route.clone(), lost: Some((thread, lost)) });
        }
    }
}
