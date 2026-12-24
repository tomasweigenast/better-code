//! The turns that ended, sent to the topic of their session, in order.

use bc_proto::{Millis, Snapshot};

use super::{Bot, OUTBOX, Route, Slot, Turned, UNKNOWN_AFTER};
use crate::{Call, Effect, Turn, render};

/// A turn that ended, and was not sent yet.
#[derive(Clone, Debug)]
pub(super) struct OutTurn {
    pub session: String,
    pub prompt: Option<String>,
    pub text: String,
    /// It began from Telegram: its last part rings, and its prompt is not shown.
    pub from_tg: bool,
    pub at: Millis,
    /// Parts already sent.
    pub done: usize,
}

impl Bot {
    /// A turn ended. It may come before or after the snapshot that says so, so
    /// it is only queued here.
    pub(super) fn turn(&mut self, turn: Turn, now: Millis) {
        let from_tg = match self.memory.says.get(&turn.session) {
            Some(say) if turn.prompt.as_deref().is_none_or(|prompt| prompt.trim() == say.text.trim()) => {
                self.memory.says.remove(&turn.session);
                true
            }
            _ => false,
        };
        self.memory.turns.insert(turn.session.clone(), Turned { from_tg, at: now });
        self.memory.used.insert(turn.session.clone(), now);
        self.outbox.push_back(OutTurn {
            session: turn.session,
            prompt: turn.prompt,
            text: turn.text,
            from_tg,
            at: now,
            done: 0,
        });
        while self.outbox.len() > OUTBOX {
            self.outbox.pop_front();
        }
    }

    /// Sends the next part of the first turn, once its topic is there.
    pub(super) fn send_turns(&mut self, snap: &Snapshot, _now: Millis, out: &mut Vec<Effect>) {
        if self.busy(|slot| matches!(slot, Slot::Turn { .. })) {
            return;
        }
        let Some(front) = self.outbox.front().cloned() else { return };
        let Some(session) = snap.session(&front.session) else { return };
        let Some(thread) = self.thread(Some(session.project)) else { return };
        let prompt = if front.from_tg { None } else { front.prompt.as_deref() };
        let parts = render::turn(&render::label(session), prompt, &front.text);
        let Some(html) = parts.get(front.done).cloned() else {
            self.outbox.pop_front();
            return;
        };
        // Only the last part of a turn from Telegram rings: the answer is there.
        let silent = !(front.from_tg && front.done + 1 == parts.len());
        let slot =
            Slot::Turn { session: front.session.clone(), project: session.project, total: parts.len() };
        self.call(
            out,
            Call::Send { topic: Some(thread), reply_to: None, html, buttons: vec![], silent },
            slot,
        );
    }

    /// Done with a part of the first turn.
    pub(super) fn turn_part_sent(&mut self, message: Option<i64>, session: &str, total: usize) {
        if let Some(id) = message {
            self.remember(id, Route::Session(session.to_owned()));
        }
        if let Some(front) = self.outbox.front_mut() {
            front.done += 1;
            if front.done >= total {
                self.outbox.pop_front();
            }
        }
    }

    /// A turn of a session that is not in the snapshot for too long is dropped.
    pub(super) fn drop_unknown_turns(&mut self, snap: &Snapshot, now: Millis) {
        while let Some(front) = self.outbox.front() {
            let unknown = snap.session(&front.session).is_none();
            if !(unknown && now - front.at > UNKNOWN_AFTER) {
                break;
            }
            self.outbox.pop_front();
        }
    }

    /// Keeps a message of the bot, so that a reply to it can be routed.
    pub(super) fn remember(&mut self, message: i64, route: Route) {
        self.memory.routes.push_back((message, route));
        while self.memory.routes.len() > super::ROUTES {
            self.memory.routes.pop_front();
        }
    }

    pub(super) fn route(&self, message: i64) -> Option<Route> {
        self.memory.routes.iter().rev().find(|(id, _)| *id == message).map(|(_, route)| route.clone())
    }
}
