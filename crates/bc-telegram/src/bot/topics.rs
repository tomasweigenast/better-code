//! The topics: one Inbox, and one for each project that has something going on.

use std::collections::BTreeSet;

use bc_domain::waits::{self, State, Wait};
use bc_proto::{Millis, ProjectId, SessionKind, Snapshot};

use super::{Bot, Slot, TOPIC_RETRY, TopicMem, clip, waits_of};
use crate::{Call, Effect, Icon};

impl Bot {
    /// The thread of a topic: `None` is the Inbox.
    pub(super) fn thread(&self, key: Option<ProjectId>) -> Option<i64> {
        match key {
            None => self.memory.inbox.thread,
            Some(pid) => self.memory.topics.get(&pid).and_then(|topic| topic.thread),
        }
    }

    pub(super) fn topic_mut(&mut self, key: Option<ProjectId>) -> &mut TopicMem {
        match key {
            None => &mut self.memory.inbox,
            Some(pid) => self.memory.topics.entry(pid).or_default(),
        }
    }

    /// The projects that want a topic: a Claude session runs there, something
    /// waits there, or a turn of it is still to be sent. Only these get one.
    pub(super) fn wanted(&self, snap: &Snapshot) -> BTreeSet<ProjectId> {
        let mut projects: BTreeSet<ProjectId> = snap
            .sessions
            .iter()
            .filter(|s| s.running() && s.kind == SessionKind::Claude)
            .map(|s| s.project)
            .collect();
        projects.extend(waits_of(snap).iter().map(Wait::project));
        projects.extend(self.outbox.iter().filter_map(|turn| snap.session(&turn.session)).map(|s| s.project));
        projects.retain(|pid| snap.project(*pid).is_some());
        projects
    }

    /// The projects whose topic is kept up to date: the wanted ones, and those
    /// that have a topic already, whatever happened to their sessions since.
    pub(super) fn with_topics(&self, snap: &Snapshot) -> BTreeSet<ProjectId> {
        let mut projects = self.wanted(snap);
        projects.extend(self.memory.topics.iter().filter(|(_, t)| t.thread.is_some()).map(|(pid, _)| *pid));
        projects.retain(|pid| snap.project(*pid).is_some());
        projects
    }

    /// Active while a session of the project works; quiet otherwise.
    fn icon(&self, snap: &Snapshot, pid: ProjectId) -> Icon {
        let working = snap.sessions.iter().any(|s| {
            s.project == pid
                && s.running()
                && s.kind == SessionKind::Claude
                && matches!(waits::state(s), State::Working | State::Compacting)
        });
        if working { Icon::Active } else { Icon::Quiet }
    }

    /// Creates the topics that are wanted and are missing, and renames and
    /// re-icons every topic that differs from what Telegram has.
    pub(super) fn topics(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        let wanted = self.wanted(snap);
        let mut todo = vec![(None, "Inbox".to_owned(), Icon::Inbox)];
        for pid in self.with_topics(snap) {
            let Some(project) = snap.project(pid) else { continue };
            // A topic that was never made waits for something to want it.
            if self.thread(Some(pid)).is_none() && !wanted.contains(&pid) {
                continue;
            }
            todo.push((Some(pid), clip(&project.name, 100), self.icon(snap, pid)));
        }
        for (key, name, icon) in todo {
            let busy = self.busy(|slot| matches!(slot, Slot::Topic { key: k, .. } if *k == key));
            if busy {
                continue;
            }
            let topic = self.topic_mut(key).clone();
            // Refused, or lost for good: a topic is tried again after a while.
            if now < topic.retry_at {
                continue;
            }
            match topic.thread {
                None => {
                    // Twice gone in a row: the user keeps deleting it, so wait a while.
                    if topic.gone >= 2 && now < topic.retry_at {
                        continue;
                    }
                    let call = Call::CreateTopic { name: name.clone(), icon };
                    self.call(out, call, Slot::Topic { key, name, icon, create: true });
                }
                Some(thread) => {
                    if topic.icon == Some(icon) && topic.name == name {
                        continue;
                    }
                    if !self.throttled_edit(&topic_key(key), now) {
                        continue;
                    }
                    let call = Call::EditTopic { topic: thread, name: name.clone(), icon };
                    self.call(out, call, Slot::Topic { key, name, icon, create: false });
                }
            }
        }
    }

    /// A topic that Telegram says is not there: it is created again, once at
    /// a time, and waits a while if it keeps going. Its messages went with it.
    pub(super) fn lost_topic(&mut self, key: Option<ProjectId>, now: Millis) {
        match key {
            // The rings that were delivered there do not ring again.
            None => self.memory.rings.clear(),
            Some(pid) => {
                if let Some(board) = self.memory.boards.get_mut(&pid) {
                    board.message = None;
                    board.pinned = false;
                    board.pin_tries = 0;
                }
                for card in self.memory.cards.values_mut().filter(|card| card.project == pid) {
                    card.message = None;
                }
            }
        }
        let topic = self.topic_mut(key);
        topic.thread = None;
        topic.gone += 1;
        if topic.gone >= 2 {
            topic.retry_at = now + TOPIC_RETRY;
        }
    }

    /// A topic that Telegram refused: tried again after a while, nothing else.
    pub(super) fn refused_topic(&mut self, key: Option<ProjectId>, now: Millis) {
        self.topic_mut(key).retry_at = now + TOPIC_RETRY;
    }

    /// A call to the topic went through: it is there, so the count starts again.
    pub(super) fn topic_ok(&mut self, key: Option<ProjectId>) {
        self.topic_mut(key).gone = 0;
    }
}

/// The key of a topic for the edit throttle.
pub(super) fn topic_key(key: Option<ProjectId>) -> String {
    match key {
        None => "topic-inbox".to_owned(),
        Some(pid) => format!("topic-{pid}"),
    }
}
