//! Decides what the bot does. Without I/O: an [`Input`] gives [`Effect`]s.
//!
//! Most of it reconciles: what Telegram should show (topics, boards, cards,
//! rings, turns) is computed from the snapshot and the memory, and the calls
//! that make it true are sent, at most one in flight per item. So a missed
//! event, a failed call or a restart only delays what is shown; it does not
//! duplicate it.

mod asks;
mod board;
mod cards;
mod commands;
mod data;
mod done;
mod route;
mod subject;
mod topics;
mod turns;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use bc_domain::waits::{self, State, Wait};
use bc_proto::{Millis, ProjectId, Session, SessionId, SessionKind, Snapshot, TelegramState, TelegramStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::render;
use asks::Ask;
use subject::Subject;

use crate::{Action, BotInfo, Buttons, Call, Effect, Icon, Incoming, Input, Sender};

/// The layout of [`Memory`]. Another version starts clean.
const VERSION: u32 = 1;
/// A wait that is still there this long after the bot saw it rings.
const RING_AFTER: Millis = 30_000;
/// A message older than this asks before it is sent.
const STALE_AFTER: Millis = 5 * 60_000;
/// Edits of one message are at least this far apart.
const EDIT_EVERY: Millis = 3_000;
/// A session that ends its turn, and whose Turn event is not here yet, gets its
/// card after this.
const GRACE: Millis = 3_000;
/// A card that was answered here takes no second answer for this long.
const ANSWER_HOLD: Millis = 30_000;
/// A session that did not ask for a Turn: its turn message is kept for this long
/// while the session is not known.
const UNKNOWN_AFTER: Millis = 60_000;
/// After a turn that begins a new one, the Working state is still the old one for this long.
const TURN_GRACE: Millis = 5_000;
/// Wrong codes before the code stops working.
const WRONG_CODES: u32 = 5;
const ROUTES: usize = 300;
const RUNG: usize = 300;
const OUTBOX: usize = 200;
const STALE_KEEP: usize = 20;
/// Topics that keep failing are retried at this pace.
const TOPIC_RETRY: Millis = 60_000;
/// A pin that fails this many times is given up: the board still gets its edits.
const PIN_TRIES: u32 = 3;

/// What survives a restart. Everything else is rebuilt from the core.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    version: u32,
    offset: i64,
    user: Option<User>,
    chat: Option<i64>,
    inbox: TopicMem,
    topics: BTreeMap<ProjectId, TopicMem>,
    boards: BTreeMap<ProjectId, BoardMem>,
    /// By the key of the wait.
    cards: BTreeMap<String, CardMem>,
    /// The ring of each wait that is still open.
    rings: BTreeMap<String, i64>,
    /// Every wait that rang, so that none rings twice.
    rung: VecDeque<String>,
    turns: BTreeMap<SessionId, Turned>,
    says: BTreeMap<SessionId, Say>,
    /// Which message is about which session or card, for replies.
    routes: VecDeque<(i64, Route)>,
    /// The session the user chose for a project.
    chosen: BTreeMap<ProjectId, SessionId>,
    /// The next id of a message that was too old. Never used twice, so that a
    /// button from before a restart does not send another message.
    next_stale: u32,
    /// When a session was last written to or ended a turn.
    used: BTreeMap<SessionId, Millis>,
    /// The last number that [`Bot::new_id`] gave.
    next_id: u64,
    /// What the buttons of the cards are about, by their number.
    shown: VecDeque<(u64, Subject)>,
    /// What the bot asked and is not over, by its number.
    asks: BTreeMap<u64, Ask>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct User {
    id: i64,
    name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct TopicMem {
    thread: Option<i64>,
    /// What Telegram has.
    name: String,
    icon: Option<Icon>,
    /// Topics the user deleted, in a row.
    gone: u32,
    retry_at: Millis,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct BoardMem {
    message: Option<i64>,
    hash: u64,
    pinned: bool,
    pin_tries: u32,
    /// The text that Telegram refused: not sent again until it changes.
    refused: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct CardMem {
    project: ProjectId,
    /// Whose wait it is: for what it says when it is over.
    session: Option<SessionId>,
    message: Option<i64>,
    /// The text without buttons, as it is now.
    text: String,
    /// Of what Telegram has.
    hash: u64,
    /// What was answered here, and when.
    answered: Option<(String, Millis)>,
    chosen: Vec<usize>,
    /// A flow, a plan or an agent, as it was shown.
    about: Option<Subject>,
    /// The text that Telegram refused: not sent again until it changes.
    refused: Option<u64>,
}

/// A Turn that came, and whether it began from Telegram.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Turned {
    from_tg: bool,
    at: Millis,
}

/// A message to a session that was written to it, until its turn answers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Say {
    text: String,
    /// The core took it.
    acked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Route {
    Session(SessionId),
    Card(String),
    /// One of the messages of something that the bot asked.
    Ask {
        id: u64,
        part: usize,
    },
}

/// What is still on the way to Telegram, and whom it is about.
#[derive(Clone, Debug)]
enum Slot {
    /// Nothing waits for the answer.
    Quiet,
    Topic {
        key: Option<ProjectId>,
        name: String,
        icon: Icon,
        create: bool,
    },
    Board {
        project: ProjectId,
        hash: u64,
        send: bool,
    },
    Pin {
        project: ProjectId,
    },
    Card {
        key: String,
        project: ProjectId,
        hash: u64,
        send: bool,
        settle: bool,
    },
    Ring {
        key: String,
    },
    Unring {
        key: String,
    },
    Turn {
        /// The [`turns::OutTurn`] it is a part of.
        turn: u64,
        session: SessionId,
        project: ProjectId,
        total: usize,
    },
    /// A message of something that the bot asked.
    Ask {
        id: u64,
        part: usize,
        project: ProjectId,
        hash: u64,
        over: bool,
    },
    /// A message that the user asked for, and what a reply to it is about.
    Said {
        route: Route,
        /// Said if it can't be sent, with the topic.
        lost: Option<(Option<i64>, String)>,
    },
    /// Given to the core; its answer comes back as [`Input::Acted`].
    Act(Box<Pending>),
}

/// What an answer from the core is about.
#[derive(Clone, Debug, Default)]
struct Pending {
    thread: Option<i64>,
    reply_to: Option<i64>,
    /// The card that this answers.
    card: Option<String>,
    /// What the bot asked, that this answers.
    ask: Option<u64>,
    /// What the card and the ask say if it works.
    how: Option<&'static str>,
    say: Option<SessionId>,
    command: Option<(SessionId, commands::Doing)>,
    screen: Option<ScreenTo>,
    /// The card whose changes were asked for, and its title.
    diff: Option<(String, String)>,
    /// The agent whose work is handed over to one of the backends.
    hand_over: Option<Subject>,
}

/// Where a screen goes.
#[derive(Clone, Debug)]
struct ScreenTo {
    session: SessionId,
    /// The message that shows it already.
    edit: Option<i64>,
    /// What goes before it.
    said: Option<String>,
}

/// A message that was too old to be sent when it came.
#[derive(Clone, Debug)]
struct Stale {
    action: Action,
    pending: Pending,
}

struct Pairing {
    code: String,
    until: Millis,
    tries: u32,
}

pub struct Bot {
    memory: Memory,
    /// What was last given to [`Effect::Save`].
    saved: Option<Value>,
    pairing: Option<Pairing>,
    info: Option<BotInfo>,
    connected: bool,
    fatal: Option<String>,
    snapshot: Snapshot,
    synced: bool,
    status_sent: Option<TelegramStatus>,
    /// Telegram said that the user blocked the bot.
    blocked: bool,
    failures: u32,
    retry_at: Millis,
    next_tag: u64,
    inflight: BTreeMap<u64, Slot>,
    /// When each wait was first seen.
    seen: BTreeMap<String, Millis>,
    /// When each message was last edited.
    edited: BTreeMap<String, Millis>,
    outbox: VecDeque<turns::OutTurn>,
    stale: BTreeMap<u32, Stale>,
    /// The commands that were sent and did not end yet.
    doing: BTreeMap<SessionId, commands::Doing>,
    /// What is said as soon as something can be sent, by topic.
    later: Vec<(Option<i64>, String)>,
}

impl Bot {
    /// `saved` is the last [`Effect::Save`]. A damaged one is as none.
    pub fn new(saved: Option<&Value>) -> Self {
        let loaded = saved
            .and_then(|value| serde_json::from_value::<Memory>(value.clone()).ok())
            .filter(|memory| memory.version == VERSION);
        let (memory, saved) = match loaded {
            Some(memory) => {
                let value = serde_json::to_value(&memory).ok();
                (memory, value)
            }
            None => (Memory { version: VERSION, ..Memory::default() }, None),
        };
        Self {
            memory,
            saved,
            pairing: None,
            info: None,
            connected: false,
            fatal: None,
            snapshot: Snapshot::default(),
            synced: false,
            status_sent: None,
            blocked: false,
            failures: 0,
            retry_at: 0,
            next_tag: 0,
            inflight: BTreeMap::new(),
            seen: BTreeMap::new(),
            edited: BTreeMap::new(),
            outbox: VecDeque::new(),
            stale: BTreeMap::new(),
            doing: BTreeMap::new(),
            later: vec![],
        }
    }

    /// The offset of the next message that it was not told about.
    pub fn offset(&self) -> i64 {
        self.memory.offset
    }

    pub fn handle(&mut self, input: Input, now: Millis) -> Vec<Effect> {
        let mut out = vec![];
        // Taken out so that the handlers can read it while they change the rest.
        let mut snap = std::mem::take(&mut self.snapshot);
        match input {
            Input::Snapshot(new) => {
                snap = *new;
                self.synced = true;
            }
            Input::Event(event) => {
                if self.synced {
                    snap.apply(*event);
                }
            }
            Input::Turn(turn) => self.turn(turn, now),
            Input::Pairing { code, until } => {
                self.pairing = Some(Pairing { code: code.0, until, tries: WRONG_CODES });
            }
            Input::Connected(info) => {
                self.connected = true;
                self.info = Some(info);
            }
            Input::Lost { reason, fatal } => {
                self.connected = false;
                if fatal {
                    self.fatal = Some(reason);
                }
            }
            Input::Incoming { items, next } => {
                self.memory.offset = self.memory.offset.max(next);
                // Saved before anything is done for these messages: after a
                // crash they are not done twice.
                self.persist(&mut out);
                for item in items {
                    self.incoming(item, &snap, now, &mut out);
                }
            }
            Input::Done { tag, result } => self.done(tag, result, now),
            Input::Acted { tag, result } => self.acted(tag, result, &snap, now, &mut out),
            Input::Tick => {}
        }
        self.step(&snap, now, &mut out);
        self.snapshot = snap;
        self.persist(&mut out);
        self.report(&mut out);
        out
    }

    /// Whether it may send anything now.
    fn ready(&self, now: Millis) -> bool {
        self.synced
            && self.connected
            && self.fatal.is_none()
            && !self.blocked
            && now >= self.retry_at
            && self.memory.user.is_some()
            && self.memory.chat.is_some()
            && self.info.as_ref().is_some_and(|info| info.topics)
    }

    fn step(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        if self.synced {
            self.prune(snap, now);
        }
        if !self.ready(now) {
            return;
        }
        self.topics(snap, now, out);
        self.boards(snap, now, out);
        self.cards(snap, now, out);
        self.commands(snap, now, out);
        self.asks(snap, now, out);
        for (thread, text) in std::mem::take(&mut self.later) {
            self.notice(out, thread, None, &text);
        }
        self.rings(snap, now, out);
        self.send_turns(snap, now, out);
    }

    /// Forgets what is gone from the core, so that it is not kept for ever.
    fn prune(&mut self, snap: &Snapshot, now: Millis) {
        self.memory.topics.retain(|pid, _| snap.project(*pid).is_some());
        self.memory.boards.retain(|pid, _| snap.project(*pid).is_some());
        self.memory.cards.retain(|_, card| snap.project(card.project).is_some());
        self.memory.asks.retain(|_, ask| snap.project(ask.project).is_some());
        self.memory
            .chosen
            .retain(|pid, sid| snap.session(sid).is_some_and(|s| s.running() && s.project == *pid));
        self.memory.used.retain(|sid, _| snap.session(sid).is_some());
        self.memory.says.retain(|sid, _| snap.session(sid).is_some_and(Session::running));
        self.memory.turns.retain(|sid, turned| match snap.session(sid) {
            None => now - turned.at <= UNKNOWN_AFTER,
            Some(s) => {
                s.running()
                    && match waits::state(s) {
                        State::Waiting => true,
                        State::Working => now - turned.at <= TURN_GRACE,
                        _ => false,
                    }
            }
        });
        self.drop_unknown_turns(snap, now);
    }

    /// Sends a message of the core: to the chat of the user, or to a topic of it.
    fn call(&mut self, out: &mut Vec<Effect>, call: Call, slot: Slot) {
        // Nothing goes out before the snapshot: the topics it talks of are not known yet.
        let Some(chat) = self.memory.chat.filter(|_| self.synced) else { return };
        self.next_tag += 1;
        self.inflight.insert(self.next_tag, slot);
        out.push(Effect::Call { tag: self.next_tag, chat, call });
    }

    fn busy(&self, pred: impl Fn(&Slot) -> bool) -> bool {
        self.inflight.values().any(pred)
    }

    /// Whether a message may be edited now. Takes it and marks it when it may.
    fn throttled_edit(&mut self, key: &str, now: Millis) -> bool {
        let due = self.edited.get(key).is_none_or(|at| now - at >= EDIT_EVERY);
        if due {
            self.edited.retain(|_, at| now - *at < EDIT_EVERY);
            self.edited.insert(key.to_owned(), now);
        }
        due
    }

    /// The only user of the bot. Every change to the core goes through it.
    fn is_user(&self, from: &Sender) -> bool {
        from.private
            && self.memory.user.as_ref().is_some_and(|user| user.id == from.id)
            && self.memory.chat == Some(from.chat)
    }

    fn incoming(&mut self, item: Incoming, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        match item {
            Incoming::Message { from, id, topic, reply_to, at, text } => {
                if !from.private {
                    return;
                }
                if let Some(code) = text.as_deref()
                    && self.pair(&from, code, now, out)
                {
                    return;
                }
                if !self.is_user(&from) {
                    // Strangers get no answer, but each wrong code counts.
                    if text.is_some()
                        && let Some(pairing) = &mut self.pairing
                    {
                        pairing.tries = pairing.tries.saturating_sub(1);
                        if pairing.tries == 0 {
                            self.pairing = None;
                        }
                    }
                    return;
                }
                self.blocked = false;
                let message = route::Message { id, topic, reply_to, at, text };
                self.message(&from, message, snap, now, out);
            }
            Incoming::Button { from, query, message, data } => {
                if !self.is_user(&from) {
                    return;
                }
                self.blocked = false;
                self.button(&from, route::Pressed { query, message, data: &data }, snap, now, out);
            }
        }
    }

    /// Makes the sender the user if the code is right. Pairing is the only
    /// thing that a stranger can do.
    fn pair(&mut self, from: &Sender, text: &str, now: Millis, out: &mut Vec<Effect>) -> bool {
        let Some(pairing) = self.pairing.as_ref() else { return false };
        if now > pairing.until {
            self.pairing = None;
            return false;
        }
        let text = text.trim();
        let code = text.strip_prefix("/start").map_or(text, str::trim);
        if !same_secret(code, &pairing.code) {
            return false;
        }
        self.pairing = None;
        let same = self.memory.user.as_ref().is_some_and(|user| user.id == from.id);
        if !same {
            self.forget_chat();
        }
        self.memory.user = Some(User { id: from.id, name: from.name.clone() });
        self.memory.chat = Some(from.chat);
        self.blocked = false;
        if self.info.as_ref().is_some_and(|info| info.topics) {
            self.notice(out, None, None, "Paired. Write in a project topic to reach its session.");
        }
        true
    }

    /// Topics, boards and everything else that is in the chat of a former user.
    fn forget_chat(&mut self) {
        let offset = self.memory.offset;
        let Memory { version, next_id, next_stale, .. } = self.memory;
        // The numbers go on, so that no button of the old chat has one that is used again.
        self.memory = Memory { version, offset, next_id, next_stale, ..Memory::default() };
        self.inflight.clear();
        self.outbox.clear();
        self.stale.clear();
        self.edited.clear();
        self.doing.clear();
        self.later.clear();
        self.failures = 0;
        self.retry_at = 0;
    }

    /// The one place where something is asked of the core for a message of
    /// Telegram. It checks the user again, so no path can skip it.
    fn emit_act(
        &mut self,
        from: &Sender,
        action: Action,
        mut pending: Pending,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        if !self.is_user(from) {
            return;
        }
        if let Action::Say { session, text } = &action {
            self.memory.says.insert(session.clone(), Say { text: text.clone(), acked: false });
            self.memory.used.insert(session.clone(), now);
            pending.say = Some(session.clone());
        }
        pending.command = commands::following(from, &action, pending.thread, now);
        if let Some(how) = pending.how {
            self.mark_answered(&pending, how, now);
        }
        self.next_tag += 1;
        let tag = self.next_tag;
        self.inflight.insert(tag, Slot::Act(Box::new(pending)));
        out.push(Effect::Act { tag, action });
    }

    fn notice(&mut self, out: &mut Vec<Effect>, thread: Option<i64>, reply_to: Option<i64>, text: &str) {
        let call =
            Call::Send { topic: thread, reply_to, html: render::notice(text), buttons: vec![], silent: true };
        self.call(out, call, Slot::Quiet);
    }

    fn report(&mut self, out: &mut Vec<Effect>) {
        let status = self.status();
        if self.status_sent.as_ref() != Some(&status) {
            self.status_sent = Some(status.clone());
            out.push(Effect::Status(status));
        }
    }

    fn status(&self) -> TelegramStatus {
        let state = match &self.fatal {
            Some(reason) => TelegramState::Failed { reason: reason.clone() },
            None if !self.connected || !self.synced => TelegramState::Connecting,
            None if self.memory.user.is_none() => TelegramState::Unpaired,
            None => TelegramState::Ready,
        };
        TelegramStatus {
            state,
            bot: self.info.as_ref().map(|info| info.username.clone()),
            user: self.memory.user.as_ref().map(|user| user.name.clone()),
            needs_topics: self.info.as_ref().is_some_and(|info| !info.topics),
        }
    }

    /// Saves the memory when it changed, and never otherwise.
    fn persist(&mut self, out: &mut Vec<Effect>) {
        // What the core has not answered yet may never be done, if this ends
        // now: it is not kept as answered.
        let mut memory = self.memory.clone();
        for slot in self.inflight.values() {
            let Slot::Act(pending) = slot else { continue };
            if let Some(card) = pending.card.as_ref().and_then(|key| memory.cards.get_mut(key)) {
                card.answered = None;
            }
            if let Some(ask) = pending.ask.and_then(|id| memory.asks.get_mut(&id)) {
                ask.answered = None;
            }
        }
        let value = serde_json::to_value(&memory).unwrap_or(Value::Null);
        if self.saved.as_ref() != Some(&value) {
            self.saved = Some(value.clone());
            out.push(Effect::Save(value));
        }
    }

    fn backoff(&mut self, now: Millis) {
        self.failures = self.failures.saturating_add(1);
        let wait = (1_000u64 << self.failures.min(6)) as Millis;
        self.retry_at = now + wait.min(TOPIC_RETRY);
    }
}

/// The key of a wait, as text: what keys the cards and the rings.
fn key_of(wait: &Wait) -> String {
    let (id, since) = wait.key();
    format!("{id}@{since}")
}

/// What waits for the user, minus what the bot does not show: shells.
fn waits_of(snap: &Snapshot) -> Vec<Wait> {
    waits::inbox(snap)
        .into_iter()
        .filter(|wait| !matches!(wait, Wait::Session(s) if s.kind == SessionKind::Shell))
        .collect()
}

fn hash_of(text: &str, buttons: &Buttons) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{buttons:?}").hash(&mut hasher);
    hasher.finish()
}

/// Cut to `max` characters, with `…` if it was cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// Compares every byte, so that the time does not say where a guess went wrong.
fn same_secret(given: &str, code: &str) -> bool {
    let (given, code) = (given.as_bytes(), code.as_bytes());
    !code.is_empty()
        && given.len() == code.len()
        && given.iter().zip(code).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}
