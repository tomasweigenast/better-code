//! The board: a message pinned in each project topic, with the sessions of the
//! project and what can be done to them.

use bc_domain::waits::{self, State};
use bc_proto::{Millis, ProjectId, Session, SessionKind, Snapshot};

use super::{BoardMem, Bot, Slot, clip, data, hash_of};
use crate::{Button, Buttons, Call, Effect, Look, Press, render};

impl Bot {
    /// The session that takes the plain text of a project: the one chosen by the
    /// user, else the one that was used or changed last.
    pub(super) fn active<'a>(&self, snap: &'a Snapshot, pid: ProjectId) -> Option<&'a Session> {
        let running: Vec<&Session> = claude_running(snap, pid).collect();
        if let Some(chosen) = self.memory.chosen.get(&pid)
            && let Some(session) = running.iter().find(|s| s.id == *chosen)
        {
            return Some(session);
        }
        running
            .into_iter()
            .max_by_key(|s| self.memory.used.get(&s.id).copied().unwrap_or(0).max(s.live.since))
    }

    pub(super) fn boards(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        for pid in self.wanted(snap) {
            let Some(thread) = self.thread(Some(pid)) else { continue };
            let busy = self.busy(
                |slot| matches!(slot, Slot::Board { project, .. } | Slot::Pin { project } if *project == pid),
            );
            if busy {
                continue;
            }
            let active = self.active(snap, pid);
            let (text, buttons) = self.board_view(snap, pid, active, now);
            let hash = hash_of(&text, &buttons);
            let key = format!("board-{pid}");
            match self.memory.boards.get(&pid).cloned() {
                Some(BoardMem { message: Some(message), pinned, .. }) => {
                    // Pinned first: a board that is not pinned is no board.
                    if !pinned {
                        self.call(out, Call::Pin { message }, Slot::Pin { project: pid });
                    } else if self.memory.boards[&pid].hash != hash && self.throttled_edit(&key, now) {
                        let call = Call::Edit { message, html: text, buttons };
                        self.call(out, call, Slot::Board { project: pid, hash, send: false });
                    }
                }
                _ => {
                    let call =
                        Call::Send { topic: Some(thread), reply_to: None, html: text, buttons, silent: true };
                    self.call(out, call, Slot::Board { project: pid, hash, send: true });
                }
            }
        }
    }

    fn board_view(
        &self,
        snap: &Snapshot,
        pid: ProjectId,
        active: Option<&Session>,
        now: Millis,
    ) -> (String, Buttons) {
        let text = render::board(snap, pid, active.map(|s| &s.id), now);
        let mut rows: Buttons = vec![];
        let running: Vec<&Session> = claude_running(snap, pid).collect();
        if running.len() > 1 {
            rows = running
                .iter()
                .map(|s| {
                    let look = if active.is_some_and(|a| a.id == s.id) { Look::Good } else { Look::Plain };
                    let button = Button {
                        text: clip(&render::label(s), 32),
                        does: Press::Data(data::select(pid, &s.id)),
                        look,
                    };
                    vec![button]
                })
                .collect();
        }
        // Only a session that got a message from Telegram can be stopped from here.
        if let Some(s) = active
            && waits::state(s) == State::Working
            && self.memory.says.contains_key(&s.id)
        {
            let stop = Button {
                text: "Stop".into(),
                does: Press::Data(data::stop(&s.id, s.live.since)),
                look: Look::Bad,
            };
            rows.push(vec![stop]);
        }
        (text, rows)
    }
}

/// The Claude sessions of a project that run, oldest first.
pub(super) fn claude_running(snap: &Snapshot, pid: ProjectId) -> impl Iterator<Item = &Session> {
    snap.sessions.iter().filter(move |s| s.project == pid && s.running() && s.kind == SessionKind::Claude)
}
