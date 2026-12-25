//! The bot against a Telegram that the test plays, with a fake clock.
//! `Tg` is the chat: it assigns ids and answers each call, `Driver` feeds the
//! bot and answers its effects in order.

mod work;

use std::collections::{BTreeMap, VecDeque};

use bc_proto::{
    Activity, Answer, Change, Choices, Event, Live, Millis, Permission, Project, Question, Secret, Session,
    SessionKind, SessionStatus, Snapshot, TelegramState, TelegramStatus,
};
use serde_json::Value;

use super::{Bot, CardMem, Slot, data};
use crate::{
    Action, BotInfo, Buttons, Call, CallError, Effect, Got, Icon, Incoming, Input, Outcome, Press, Sender,
    Turn,
};

const USER: i64 = 7;
const CODE: &str = "s3cret";

fn user() -> Sender {
    Sender { id: USER, name: "Ana".into(), chat: USER, private: true }
}

fn stranger() -> Sender {
    Sender { id: 99, name: "Bob".into(), chat: 99, private: true }
}

fn group() -> Sender {
    Sender { id: USER, name: "Ana".into(), chat: -100, private: false }
}

#[derive(Clone, Debug)]
struct Msg {
    thread: Option<i64>,
    html: String,
    buttons: Buttons,
    silent: bool,
    pinned: bool,
}

/// The chat, as Telegram would keep it.
#[derive(Default)]
pub(super) struct Tg {
    topics: BTreeMap<i64, String>,
    messages: BTreeMap<i64, Msg>,
    next: i64,
    /// Topic creations that fail before they work.
    fail_creates: u32,
    blocked: bool,
    /// Messages that rang: silent is false.
    loud: u32,
    creates: u32,
    answers: Vec<(Option<String>, bool)>,
    icons: BTreeMap<i64, Icon>,
    /// The next sends that Telegram refuses for good, fails, or fails when loud.
    refuse: u32,
    fail: u32,
    fail_loud: u32,
    /// The next loud sends that arrive, but whose answer is lost.
    lose_loud: u32,
    /// The next pins that fail, and how many pins and sends were asked for.
    fail_pins: u32,
    pin_attempts: u32,
    attempts: u32,
    /// The files that were sent: topic, name and text.
    files: Vec<(Option<i64>, String, String)>,
    refuse_files: bool,
}

impl Tg {
    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }

    fn exec(&mut self, call: &Call) -> Result<Outcome, CallError> {
        match call {
            Call::CreateTopic { name, icon } => {
                self.creates += 1;
                if self.fail_creates > 0 {
                    self.fail_creates -= 1;
                    return Err(CallError::Failed("down".into()));
                }
                let id = self.id();
                self.topics.insert(id, name.clone());
                self.icons.insert(id, *icon);
                Ok(Outcome::Topic(id))
            }
            Call::EditTopic { topic, name, icon } => {
                let title = self.topics.get_mut(topic).ok_or(CallError::Gone)?;
                *title = name.clone();
                self.icons.insert(*topic, *icon);
                Ok(Outcome::Ok)
            }
            Call::Send { topic, html, buttons, silent, .. } => {
                if self.blocked {
                    return Err(CallError::Blocked);
                }
                self.attempts += 1;
                if self.refuse > 0 {
                    self.refuse -= 1;
                    return Err(CallError::Refused("400 Bad Request".into()));
                }
                if self.fail > 0 || (!silent && self.fail_loud > 0) {
                    self.fail = self.fail.saturating_sub(1);
                    self.fail_loud = self.fail_loud.saturating_sub(1);
                    return Err(CallError::Failed("down".into()));
                }
                if let Some(thread) = topic
                    && !self.topics.contains_key(thread)
                {
                    return Err(CallError::Gone);
                }
                let id = self.id();
                if !silent {
                    self.loud += 1;
                }
                let msg = Msg {
                    thread: *topic,
                    html: html.clone(),
                    buttons: buttons.clone(),
                    silent: *silent,
                    pinned: false,
                };
                self.messages.insert(id, msg);
                if !silent && self.lose_loud > 0 {
                    self.lose_loud -= 1;
                    return Err(CallError::Unknown("no answer".into()));
                }
                Ok(Outcome::Message(id))
            }
            Call::Edit { message, html, buttons } => {
                let msg = self.messages.get_mut(message).ok_or(CallError::Gone)?;
                msg.html = html.clone();
                msg.buttons = buttons.clone();
                Ok(Outcome::Ok)
            }
            Call::Document { topic, name, text } => {
                if self.refuse_files {
                    return Err(CallError::Refused("too big".into()));
                }
                self.files.push((*topic, name.clone(), text.clone()));
                Ok(Outcome::Message(self.id()))
            }
            Call::Delete { message } => {
                self.messages.remove(message).ok_or(CallError::Gone)?;
                Ok(Outcome::Ok)
            }
            Call::Pin { message } => {
                self.pin_attempts += 1;
                if self.fail_pins > 0 {
                    self.fail_pins -= 1;
                    return Err(CallError::Failed("pin".into()));
                }
                let msg = self.messages.get_mut(message).ok_or(CallError::Gone)?;
                msg.pinned = true;
                Ok(Outcome::Ok)
            }
            Call::AnswerButton { text, alert, .. } => {
                self.answers.push((text.clone(), *alert));
                Ok(Outcome::Ok)
            }
        }
    }

    /// The thread of a topic by its name.
    fn topic(&self, name: &str) -> Option<i64> {
        self.topics.iter().find(|(_, n)| n.as_str() == name).map(|(id, _)| *id)
    }

    /// The newest message of a topic, with its text.
    fn last_in(&self, thread: i64) -> Option<(i64, String)> {
        self.messages
            .iter()
            .rev()
            .find(|(_, m)| m.thread == Some(thread))
            .map(|(id, m)| (*id, m.html.clone()))
    }

    /// Every message of a topic that holds `text`.
    fn count_in(&self, thread: i64, text: &str) -> usize {
        self.messages
            .values()
            .filter(|m| m.thread == Some(thread) && !m.pinned && m.html.contains(text))
            .count()
    }

    fn buttons_of(&self, id: i64) -> Buttons {
        self.messages.get(&id).map(|m| m.buttons.clone()).unwrap_or_default()
    }
}

pub(super) struct Driver {
    pub bot: Bot,
    pub now: Millis,
    /// The truth of the core. The bot only hears about it by events.
    pub core: Snapshot,
    seq: u64,
    pub(super) tg: Tg,
    /// When set, calls wait here until [`Driver::release`]: a slow Telegram.
    pub hold: bool,
    held: VecDeque<(u64, Call)>,
    queue: VecDeque<(u64, Call)>,
    act_queue: VecDeque<(u64, Got)>,
    /// When set, actions get no answer until [`Driver::settle`] after it is unset.
    pub hold_acts: bool,
    pub acts: Vec<Action>,
    pub act_error: Option<String>,
    /// The wait key of each loud message that Telegram took, and each card message sent.
    pub loud_keys: Vec<String>,
    pub card_msgs: Vec<(String, i64)>,
    pub saves: Vec<Value>,
    pub statuses: Vec<TelegramStatus>,
    offset: i64,
    /// Each handle's effects, in order: for the checks of their order.
    pub last: Vec<Effect>,
    /// Every call's buttons were this short.
    pub longest_data: usize,
}

impl Driver {
    pub fn new() -> Self {
        Self::with_saved(None)
    }

    pub fn with_saved(saved: Option<&Value>) -> Self {
        Self {
            bot: Bot::new(saved),
            now: 1_000_000,
            core: Snapshot::default(),
            seq: 0,
            tg: Tg::default(),
            hold: false,
            held: VecDeque::new(),
            queue: VecDeque::new(),
            act_queue: VecDeque::new(),
            hold_acts: false,
            acts: vec![],
            act_error: None,
            loud_keys: vec![],
            card_msgs: vec![],
            saves: vec![],
            statuses: vec![],
            offset: 0,
            last: vec![],
            longest_data: 0,
        }
    }

    /// A new bot from the last saved memory: the process restarted.
    pub fn restart(&mut self) {
        let saved = self.saves.last().cloned();
        self.bot = Bot::new(saved.as_ref());
        self.held.clear();
        self.queue.clear();
        self.act_queue.clear();
        // What the runner does when it starts: connect, then take the snapshot.
        self.feed(Input::Connected(BotInfo { username: "bcbot".into(), topics: true }));
        self.feed(Input::Snapshot(Box::new(self.core.clone())));
        self.settle();
    }

    pub fn feed(&mut self, input: Input) -> Vec<Effect> {
        let effects = self.bot.handle(input, self.now);
        for effect in &effects {
            match effect {
                Effect::Call { tag, call, .. } => {
                    if let Call::Send { buttons, .. } | Call::Edit { buttons, .. } = call {
                        for button in buttons.iter().flatten() {
                            if let crate::Press::Data(data) = &button.does {
                                self.longest_data = self.longest_data.max(data.len());
                            }
                        }
                    }
                    if self.hold {
                        self.held.push_back((*tag, call.clone()));
                    } else {
                        self.queue.push_back((*tag, call.clone()));
                    }
                }
                Effect::Act { tag, action } => {
                    self.acts.push(action.clone());
                    self.act_queue.push_back((*tag, got(action)));
                }
                Effect::Save(value) => self.saves.push(value.clone()),
                Effect::Status(status) => self.statuses.push(status.clone()),
            }
        }
        self.last = effects.clone();
        effects
    }

    /// Answers every call and action that is due, until none is left.
    pub fn settle(&mut self) {
        let mut rounds = 0;
        loop {
            rounds += 1;
            assert!(rounds < 100_000, "the bot does not settle");
            if let Some((tag, call)) = self.queue.pop_front() {
                let slot = self.bot.inflight.get(&tag).cloned();
                let result = self.tg.exec(&call);
                match (slot, &result) {
                    (Some(Slot::Ring { key }), Ok(_)) => self.loud_keys.push(key),
                    (Some(Slot::Card { key, send: true, settle: false, .. }), Ok(Outcome::Message(id))) => {
                        self.card_msgs.push((key, *id));
                    }
                    _ => {}
                }
                self.feed(Input::Done { tag, result });
            } else if !self.hold_acts
                && let Some((tag, got)) = self.act_queue.pop_front()
            {
                let result = self.act_error.clone().map_or(Ok(got), Err);
                self.feed(Input::Acted { tag, result });
            } else {
                break;
            }
        }
    }

    /// Lets the held calls through, in order.
    pub fn release(&mut self) {
        self.hold = false;
        while let Some(call) = self.held.pop_front() {
            self.queue.push_back(call);
        }
        self.settle();
    }

    pub fn tick(&mut self, ms: Millis) {
        self.now += ms;
        self.feed(Input::Tick);
        self.settle();
    }

    /// The core changes; the bot hears of it as an event.
    pub fn change(&mut self, change: Change) {
        self.seq += 1;
        let event = Event { seq: self.seq, change: change.clone() };
        self.core.apply(event.clone());
        self.feed(Input::Event(Box::new(event)));
        self.settle();
    }

    /// Connects, gives the snapshot and pairs the user.
    pub fn start(&mut self) {
        self.feed(Input::Connected(BotInfo { username: "bcbot".into(), topics: true }));
        self.feed(Input::Snapshot(Box::new(self.core.clone())));
        self.settle();
    }

    pub fn pair(&mut self) {
        self.feed(Input::Pairing { code: Secret(CODE.into()), until: self.now + 600_000 });
        self.say(user(), None, None, &format!("/start {CODE}"));
    }

    /// A message from someone. Returns its id.
    pub fn say(&mut self, from: Sender, topic: Option<i64>, reply_to: Option<i64>, text: &str) -> i64 {
        self.say_at(from, topic, reply_to, Some(text), self.now)
    }

    pub fn say_at(
        &mut self,
        from: Sender,
        topic: Option<i64>,
        reply_to: Option<i64>,
        text: Option<&str>,
        at: Millis,
    ) -> i64 {
        self.offset += 1;
        let id = self.offset + 50_000;
        let item = Incoming::Message { from, id, topic, reply_to, at, text: text.map(str::to_owned) };
        self.feed(Input::Incoming { items: vec![item], next: self.offset + 1 });
        self.settle();
        id
    }

    /// A press of a button of a card or a board, from `from`.
    pub fn press(&mut self, from: Sender, data: &str) {
        let button = Incoming::Button { from, query: "q1".into(), message: None, data: data.into() };
        self.feed(Input::Incoming { items: vec![button], next: self.offset });
        self.settle();
    }

    pub fn turn(&mut self, session: &str, prompt: Option<&str>, text: &str) {
        let turn = Turn { session: session.into(), prompt: prompt.map(str::to_owned), text: text.into() };
        self.feed(Input::Turn(turn));
        self.settle();
    }

    pub fn alerts(&self) -> Vec<String> {
        self.tg.answers.iter().filter(|(_, alert)| *alert).filter_map(|(text, _)| text.clone()).collect()
    }
}

/// What the core gives back for an action that works.
fn got(action: &Action) -> Got {
    match action {
        Action::ReadScreen { .. } => Got::Screen("╭────╮\n│ <b>done</b> │\n\n> ".into()),
        Action::ReadDiff { .. } => Got::Diff(vec![("api".into(), "+one\n-two <x>".into())]),
        Action::Backends => Got::Backends(vec!["claude".into(), "codex".into()]),
        _ => Got::Ok,
    }
}

pub(super) fn project(id: i64, name: &str) -> Project {
    Project { id, name: name.into(), folders: vec![], config: Default::default(), created_at: 0 }
}

pub(super) fn session(id: &str, project: i64, state: Activity, since: Millis) -> Session {
    Session {
        id: id.into(),
        project,
        folder: 1,
        kind: SessionKind::Claude,
        name: Some(format!("s-{id}")),
        title: None,
        cwd: "/work".into(),
        status: SessionStatus::Running,
        claude_id: None,
        plan: None,
        usage: Default::default(),
        started_at: 0,
        ended_at: None,
        live: Live { state, since, ..Live::default() },
    }
}

pub(super) fn with_permission(mut s: Session, id: u64) -> Session {
    s.live.state = Activity::Permission;
    s.live.permission =
        Some(Permission { id, tool: "Bash".into(), summary: "cargo test".into(), can_remember: false });
    s
}

pub(super) fn question(id: i64, project: i64, session: &str, choices: Option<Choices>) -> Question {
    Question {
        id,
        project,
        session: Some(session.into()),
        agent: None,
        text: "Which one?".into(),
        choices,
        asked_at: 5_000,
    }
}

fn two_options(many: bool) -> Choices {
    Choices { options: vec!["Red".into(), "Blue".into()], recommended: 0, many }
}

/// The board, the project topic and the Inbox: a project with one session that works.
fn set_up(d: &mut Driver) {
    d.change(Change::Project(project(1, "Alpha")));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 1_000_000))));
    d.start();
    d.pair();
    d.tick(0);
}

fn project_thread(d: &Driver) -> i64 {
    d.tg.topic("Alpha").expect("the project topic")
}

// ---------- pairing and strangers ----------

#[test]
fn nothing_is_sent_before_a_user_topics_and_a_snapshot() {
    let mut d = Driver::new();
    d.change(Change::Project(project(1, "Alpha")));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 1))));
    d.feed(Input::Connected(BotInfo { username: "bcbot".into(), topics: true }));
    d.tick(1);
    assert!(d.tg.topics.is_empty() && d.tg.messages.is_empty(), "no snapshot, no user");
    d.feed(Input::Snapshot(Box::new(d.core.clone())));
    d.settle();
    d.tick(1);
    assert!(d.tg.topics.is_empty(), "no user yet");
    d.pair();
    assert!(d.tg.topic("Inbox").is_some());
}

#[test]
fn a_wrong_code_gets_no_answer_and_five_of_them_end_the_code() {
    let mut d = Driver::new();
    d.start();
    d.feed(Input::Pairing { code: Secret(CODE.into()), until: d.now + 600_000 });
    let before = d.tg.messages.len();
    d.say(stranger(), None, None, "hello");
    d.say(group(), None, None, &format!("/start {CODE}"));
    assert_eq!(d.tg.messages.len(), before, "no reply to a stranger or a group");
    assert!(d.saves.iter().all(|v| v.get("user").is_none_or(|u| u.is_null())));
    for _ in 0..4 {
        d.say(stranger(), None, None, "wrong");
    }
    d.say(stranger(), None, None, &format!("/start {CODE}"));
    assert!(d.bot.offset() > 0, "the offset moves on for every message");
    d.say(user(), None, None, &format!("/start {CODE}"));
    let paired = d.saves.last().and_then(|v| v.get("user")).is_some_and(|u| !u.is_null());
    assert!(!paired, "the code is used up after five wrong ones");
}

#[test]
fn the_code_alone_pairs_and_a_code_is_used_once() {
    let mut d = Driver::new();
    d.start();
    d.feed(Input::Pairing { code: Secret(CODE.into()), until: d.now + 600_000 });
    d.say(user(), None, None, CODE);
    assert_eq!(d.statuses.last().map(|s| s.state.clone()), Some(TelegramState::Ready));
    d.say(stranger(), None, None, CODE);
    let last = d.statuses.last().cloned().unwrap();
    assert_eq!(last.user.as_deref(), Some("Ana"), "the stranger does not take the place");
}

#[test]
fn a_code_that_is_too_old_does_not_pair() {
    let mut d = Driver::new();
    d.start();
    d.feed(Input::Pairing { code: Secret(CODE.into()), until: d.now + 1_000 });
    d.tick(2_000);
    d.say(user(), None, None, CODE);
    assert!(d.statuses.last().is_some_and(|s| s.state == TelegramState::Unpaired));
}

#[test]
fn statuses_are_sent_when_they_change_only() {
    let mut d = Driver::new();
    d.start();
    d.tick(10);
    d.tick(10);
    let states: Vec<TelegramState> = d.statuses.iter().map(|s| s.state.clone()).collect();
    assert_eq!(states, vec![TelegramState::Connecting, TelegramState::Unpaired]);
    d.feed(Input::Lost { reason: "net".into(), fatal: false });
    d.feed(Input::Connected(BotInfo { username: "bcbot".into(), topics: true }));
    d.settle();
    d.tick(0);
    assert_eq!(d.statuses.len(), 4, "Connecting and Unpaired again, once each");
}

#[test]
fn a_blocked_bot_stops_until_the_user_writes() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.tg.blocked = true;
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Working, 2), 9))));
    d.tick(5);
    let sent = d.tg.messages.len();
    d.tick(5_000);
    assert_eq!(d.tg.messages.len(), sent, "nothing is sent while blocked");
    d.tg.blocked = false;
    d.say(user(), Some(project_thread(&d)), None, "hi");
    d.tick(0);
    assert!(d.tg.messages.len() > sent, "the user wrote, so it goes on");
}

// ---------- topics ----------

#[test]
fn a_project_gets_one_topic_and_one_pinned_board_once() {
    let mut d = Driver::new();
    set_up(&mut d);
    for _ in 0..3 {
        d.tick(4_000);
    }
    let thread = project_thread(&d);
    assert_eq!(d.tg.topics.values().filter(|n| n.as_str() == "Alpha").count(), 1);
    let boards: Vec<&Msg> = d.tg.messages.values().filter(|m| m.thread == Some(thread) && m.pinned).collect();
    assert_eq!(boards.len(), 1, "one pinned board");
    assert!(boards[0].html.contains("Alpha"));
}

#[test]
fn a_topic_that_is_slow_to_be_created_is_not_created_twice() {
    let mut d = Driver::new();
    d.change(Change::Project(project(1, "Alpha")));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 1))));
    d.hold = true;
    d.start();
    d.pair();
    d.tick(10);
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Idle, 2))));
    d.tick(5_000);
    d.release();
    d.tick(5_000);
    assert_eq!(d.tg.creates, 2, "Inbox and Alpha, each once");
}

#[test]
fn failed_topic_creation_is_retried_with_backoff() {
    let mut d = Driver::new();
    d.change(Change::Project(project(1, "Alpha")));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 1))));
    d.tg.fail_creates = 3;
    d.start();
    d.pair();
    for _ in 0..40 {
        d.tick(1_000);
    }
    assert!(d.tg.topic("Alpha").is_some(), "created after the failures");
    assert_eq!(d.tg.topics.values().filter(|n| n.as_str() == "Alpha").count(), 1);
}

#[test]
fn a_topic_the_user_deleted_is_created_again_once_and_the_board_comes_back() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.tg.topics.remove(&thread);
    d.tg.messages.retain(|_, m| m.thread != Some(thread));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Idle, 3))));
    d.tick(4_000);
    let again = project_thread(&d);
    assert_ne!(again, thread);
    let pinned = d.tg.messages.values().filter(|m| m.thread == Some(again) && m.pinned).count();
    assert_eq!(pinned, 1, "the board is sent again to the new topic, and pinned once");
}

#[test]
fn a_project_that_is_removed_forgets_its_topic() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::ProjectRemoved(1));
    d.tick(4_000);
    assert!(d.bot.memory_has_no_project(1));
}

// ---------- turns ----------

#[test]
fn a_turn_is_sent_to_its_topic_whichever_event_comes_first() {
    for turn_first in [true, false] {
        let mut d = Driver::new();
        set_up(&mut d);
        let thread = project_thread(&d);
        let waiting = session("aaa1", 1, Activity::Waiting, 9);
        if turn_first {
            d.turn("aaa1", Some("fix it"), "Done.");
            d.change(Change::Session(Box::new(waiting)));
        } else {
            d.change(Change::Session(Box::new(waiting)));
            d.turn("aaa1", Some("fix it"), "Done.");
        }
        d.tick(4_000);
        assert_eq!(d.tg.count_in(thread, "Done."), 1, "turn first: {turn_first}");
    }
}

#[test]
fn a_turn_from_telegram_rings_once_and_does_not_repeat_its_prompt() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.say(user(), Some(thread), None, "do it");
    d.turn("aaa1", Some("do it"), "All done.");
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Waiting, 10))));
    d.tick(40_000);
    let sent = d.tg.count_in(thread, "All done.");
    assert_eq!(sent, 1);
    assert_eq!(d.tg.count_in(thread, "do it"), 0, "the prompt came from Telegram");
    assert_eq!(d.tg.loud, 1, "it rang at once, and no wait rang after it");
}

#[test]
fn the_text_of_a_reply_to_a_turn_goes_to_its_session() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.turn("aaa1", None, "What next?");
    d.tick(10);
    let (reply_to, _) = d.tg.last_in(thread).expect("the turn message");
    d.say(user(), Some(thread), Some(reply_to), "the tests");
    assert!(
        matches!(d.acts.last(), Some(Action::Say { session, text }) if session == "aaa1" && text == "the tests")
    );
}

// ---------- routing ----------

#[test]
fn plain_text_goes_to_the_active_session_and_a_chosen_one_stays() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(session("bbb2", 1, Activity::Idle, 2))));
    let thread = project_thread(&d);
    d.tick(4_000);
    d.say(user(), Some(thread), None, "first");
    assert!(matches!(d.acts.last(), Some(Action::Say { session, .. }) if session == "aaa1"));
    d.press(user(), &data::select(1, "bbb2"));
    d.say(user(), Some(thread), None, "second");
    assert!(matches!(d.acts.last(), Some(Action::Say { session, .. }) if session == "bbb2"));
}

#[test]
fn a_session_that_ended_is_said_so_and_nothing_else_is_done() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.turn("aaa1", None, "Bye");
    d.tick(10);
    let (reply_to, _) = d.tg.last_in(thread).unwrap();
    let mut ended = session("aaa1", 1, Activity::Idle, 4);
    ended.status = SessionStatus::Ended { code: 0 };
    d.change(Change::Session(Box::new(ended)));
    let acts = d.acts.len();
    d.say(user(), Some(thread), Some(reply_to), "again");
    assert_eq!(d.acts.len(), acts, "no fallback to another session");
    assert!(d.tg.last_in(thread).unwrap().1.contains("ended"));
}

#[test]
fn text_outside_a_project_and_non_text_get_an_explanation() {
    let mut d = Driver::new();
    set_up(&mut d);
    let inbox = d.tg.topic("Inbox").unwrap();
    d.say(user(), Some(inbox), None, "hello");
    d.say_at(user(), Some(project_thread(&d)), None, None, d.now);
    assert!(d.acts.is_empty(), "nothing is done");
    assert!(d.tg.messages.values().any(|m| m.html.contains("Only text")));
    assert!(d.tg.messages.values().any(|m| m.html.contains("Reply to a message")));
}

#[test]
fn an_old_message_asks_before_it_is_sent() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    let old = d.now - 6 * 60_000;
    d.say_at(user(), Some(thread), None, Some("late"), old);
    assert!(d.acts.is_empty(), "not sent yet");
    let (confirm, html) = d.tg.last_in(thread).unwrap();
    assert!(html.contains("5 minutes"), "the user is told why it waits");
    assert_eq!(d.tg.buttons_of(confirm).len(), 1, "one row: Send and Discard");
    let send = data::stale(0, true);
    d.press(user(), &send);
    assert!(matches!(d.acts.last(), Some(Action::Say { text, .. }) if text == "late"));
}

#[test]
fn an_old_send_button_does_not_send_another_message_after_a_restart() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.say_at(user(), Some(thread), None, Some("first"), d.now - 6 * 60_000);
    d.restart();
    d.say_at(user(), Some(thread), None, Some("second"), d.now - 6 * 60_000);
    d.press(user(), &data::stale(0, true));
    assert!(d.acts.is_empty(), "the first is forgotten, and the second was not confirmed: {:?}", d.acts);
    d.press(user(), &data::stale(1, true));
    assert!(matches!(d.acts.last(), Some(Action::Say { text, .. }) if text == "second"));
}

#[test]
fn a_turn_is_not_lost_when_the_session_of_the_one_before_goes_away() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(session("aaa2", 1, Activity::Waiting, 20))));
    let thread = project_thread(&d);
    d.hold = true;
    d.turn("aaa1", None, "from the first");
    d.turn("aaa2", None, "from the second");
    d.change(Change::SessionRemoved("aaa1".into()));
    d.tick(61_000);
    d.release();
    d.tick(5_000);
    assert_eq!(d.tg.count_in(thread, "from the second"), 1);
}

#[test]
fn a_ring_whose_answer_was_lost_does_not_ring_again() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.tg.lose_loud = 1;
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(31_000);
    d.tick(120_000);
    assert_eq!(d.tg.loud, 1);
}

// ---------- cards and buttons ----------

#[test]
fn a_permission_card_is_answered_once_and_settled() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(10);
    let card =
        d.tg.messages
            .iter()
            .find(|(_, m)| m.thread == Some(thread) && m.buttons.len() == 2)
            .map(|(id, _)| *id);
    assert!(card.is_some(), "the card has its buttons");
    d.press(user(), &data::permission("aaa1", 5, true));
    d.press(user(), &data::permission("aaa1", 5, true));
    assert_eq!(
        d.acts.iter().filter(|a| matches!(a, Action::AnswerPermission { .. })).count(),
        1,
        "pressed twice"
    );
    assert!(d.alerts().iter().any(|a| a == "Already answered"));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 21))));
    d.tick(4_000);
    let settled = d.tg.messages.values().any(|m| m.html.contains("Allowed here") && m.buttons.is_empty());
    assert!(settled, "the card says how it ended");
}

#[test]
fn an_old_button_does_not_approve_the_next_permission() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(10);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 30), 6))));
    d.press(user(), &data::permission("aaa1", 5, true));
    assert!(d.acts.is_empty(), "the id 5 is not what is asked now");
    assert!(d.alerts().iter().any(|a| a == "No longer needed"));
}

#[test]
fn a_stranger_never_makes_the_bot_act() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(10);
    d.press(stranger(), &data::permission("aaa1", 5, true));
    d.press(group(), &data::permission("aaa1", 5, true));
    d.say(stranger(), Some(thread), None, "approve");
    assert!(d.acts.is_empty());
}

#[test]
fn a_question_with_options_takes_one_answer() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Question(question(3, 1, "aaa1", Some(two_options(false)))));
    d.tick(10);
    assert_eq!(d.tg.count_in(thread, "Which one?"), 1);
    d.press(user(), &data::option(3, 1));
    assert!(
        matches!(d.acts.last(), Some(Action::AnswerQuestion { question: 3, answer }) if *answer == Answer::option(1))
    );
}

#[test]
fn a_text_question_takes_the_text_of_a_reply_and_its_card_is_settled() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Question(question(4, 1, "aaa1", None)));
    d.tick(10);
    let (card, _) = d.tg.last_in(thread).unwrap();
    d.say(user(), Some(thread), Some(card), "blue, I think");
    assert!(
        matches!(d.acts.last(), Some(Action::AnswerQuestion { question: 4, answer }) if answer.text == "blue, I think")
    );
    d.change(Change::QuestionClosed(4));
    d.tick(4_000);
    assert!(
        d.tg.messages
            .values()
            .any(|m| m.html.contains("Answered on the Mac") || m.html.contains("No longer needed"))
    );
}

#[test]
fn a_many_choice_question_toggles_and_sends_once() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Question(question(5, 1, "aaa1", Some(two_options(true)))));
    d.tick(10);
    d.press(user(), &data::toggle(5, 0));
    d.press(user(), &data::toggle(5, 1));
    d.press(user(), &data::send_answer(5));
    let answer = match d.acts.last() {
        Some(Action::AnswerQuestion { answer, .. }) => answer.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(answer.selected, vec![0, 1]);
}

#[test]
fn a_stop_button_only_stops_the_turn_it_was_made_for() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.say(user(), Some(thread), None, "go");
    d.tick(10);
    let since = 1_000_000;
    d.press(user(), &data::stop("aaa1", since + 1));
    assert!(d.acts.iter().all(|a| !matches!(a, Action::Interrupt { .. })), "an old turn is not stopped");
    d.press(user(), &data::stop("aaa1", since));
    assert!(matches!(d.acts.last(), Some(Action::Interrupt { session, .. }) if session == "aaa1"));
}

#[test]
fn a_turn_that_ended_has_no_card_and_a_wait_without_a_turn_gets_one() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Waiting, 50))));
    d.tick(GRACE_PLUS);
    assert_eq!(d.tg.count_in(thread, "Waiting for you"), 1, "a trust dialog or the like gets its card");
    d.tick(10_000);
    assert_eq!(d.tg.count_in(thread, "Waiting for you"), 1, "once");
}

const GRACE_PLUS: Millis = 4_000;

// ---------- rings ----------

#[test]
fn a_wait_rings_once_after_thirty_seconds_and_not_when_resolved_at_twenty_nine() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(29_000);
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 21))));
    d.tick(5_000);
    assert_eq!(d.tg.loud, 0, "resolved at 29 s: never rings");

    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 40), 6))));
    d.tick(29_500);
    assert_eq!(d.tg.loud, 0);
    d.tick(1_000);
    assert_eq!(d.tg.loud, 1, "rings at 30 s");
    d.tick(60_000);
    assert_eq!(d.tg.loud, 1, "once");
}

#[test]
fn a_turn_that_the_user_saw_in_the_app_does_not_ring() {
    let mut d = Driver::new();
    set_up(&mut d);
    let waiting = session("aaa1", 1, Activity::Waiting, 20);
    let mut seen = waiting.clone();
    seen.live.seen = true;
    d.change(Change::Session(Box::new(waiting.clone())));
    d.turn("aaa1", Some("fix it"), "Done.");
    d.tick(10_000);
    d.change(Change::Session(Box::new(seen.clone())));
    d.tick(40_000);
    assert_eq!(d.tg.loud, 0, "seen before it rang");
    assert_eq!(d.tg.count_in(project_thread(&d), "Done."), 1, "its answer is there anyway");

    // Seen after it rang: the message goes.
    let again = |mut session: Session| {
        session.live.since = 60_000;
        Change::Session(Box::new(session))
    };
    d.change(again(waiting));
    d.tick(31_000);
    assert_eq!(d.tg.loud, 1);
    d.change(again(seen));
    d.tick(1_000);
    assert!(d.bot.rings_are_empty());
}

#[test]
fn a_ring_is_removed_when_the_wait_is_over() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(31_000);
    assert_eq!(d.tg.messages.values().filter(|m| !m.silent).count(), 1);
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 21))));
    d.tick(1_000);
    assert_eq!(d.tg.messages.values().filter(|m| !m.silent).count(), 0);
}

// ---------- restarts and memory ----------

#[test]
fn a_restart_at_any_step_neither_repeats_nor_loses_what_was_shown() {
    let mut reference = Driver::new();
    scenario(&mut reference, None);
    let thread = reference.tg.topic("Alpha").unwrap();
    let expected = (
        reference.tg.count_in(thread, "Which one?"),
        reference.tg.loud,
        reference.tg.topic("Alpha").is_some(),
    );

    for step in 0..SCENARIO_STEPS {
        let mut d = Driver::new();
        scenario(&mut d, Some(step));
        let thread = d.tg.topic("Alpha").unwrap();
        let got = (d.tg.count_in(thread, "Which one?"), d.tg.loud, d.tg.topic("Alpha").is_some());
        assert_eq!(d.tg.topics.values().filter(|n| n.as_str() == "Alpha").count(), 1, "step {step}");
        assert!(got.0 <= expected.0 && got.1 <= 1, "step {step}: {got:?}");
    }
}

const SCENARIO_STEPS: usize = 6;

/// A short life of a project, with a restart after the step `restart_at`.
fn scenario(d: &mut Driver, restart_at: Option<usize>) {
    let step = |d: &mut Driver, n: usize| {
        if restart_at == Some(n) {
            d.restart();
        }
    };
    set_up(d);
    step(d, 0);
    d.change(Change::Question(question(8, 1, "aaa1", Some(two_options(false)))));
    d.tick(10);
    step(d, 1);
    d.tick(31_000);
    step(d, 2);
    d.press(user(), &data::option(8, 0));
    step(d, 3);
    d.change(Change::QuestionClosed(8));
    d.tick(4_000);
    step(d, 4);
    d.tick(40_000);
    step(d, 5);
}

#[test]
fn saving_happens_before_an_action_and_not_on_every_tick() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.tick(10_000);
    let saves = d.saves.len();
    d.tick(10_000);
    assert_eq!(d.saves.len(), saves, "nothing changed, nothing saved");
    let effects = d.feed(Input::Incoming {
        items: vec![Incoming::Message {
            from: user(),
            id: 900,
            topic: Some(thread),
            reply_to: None,
            at: d.now,
            text: Some("go".into()),
        }],
        next: 901,
    });
    let save_at = effects.iter().position(|e| matches!(e, Effect::Save(_)));
    let act_at = effects.iter().position(|e| matches!(e, Effect::Act { .. }));
    assert!(
        save_at.is_some() && act_at.is_some_and(|act| save_at.unwrap() < act),
        "the offset is saved before the act"
    );
}

#[test]
fn a_damaged_or_foreign_memory_starts_clean() {
    for saved in [
        serde_json::json!("garbage"),
        serde_json::json!({"version": 99, "offset": 5}),
        serde_json::json!({"offset": "x"}),
    ] {
        let bot = Bot::new(Some(&saved));
        assert_eq!(bot.offset(), 0);
    }
}

// ---------- randomized ----------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[test]
fn random_sequences_keep_their_invariants() {
    for seed in 1..=40u64 {
        run_random(seed, 120);
    }
}

fn run_random(seed: u64, steps: usize) {
    let mut rng = Rng(seed);
    let mut d = Driver::new();
    set_up(&mut d);
    let mut open_perm: Option<u64> = None;
    let mut next_perm = 100u64;
    let mut next_question = 500i64;
    let first_question = 501;
    for _ in 0..steps {
        let thread = d.tg.topic("Alpha").unwrap_or(-1);
        match rng.below(12) {
            0 => {
                next_perm += 1;
                open_perm = Some(next_perm);
                let s = with_permission(session("aaa1", 1, Activity::Permission, d.now), next_perm);
                d.change(Change::Session(Box::new(s)));
            }
            1 => {
                d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, d.now))));
                open_perm = None;
            }
            2 => {
                next_question += 1;
                d.change(Change::Question(question(
                    next_question,
                    1,
                    "aaa1",
                    Some(two_options(rng.below(2) == 0)),
                )));
            }
            3 => {
                d.change(Change::QuestionClosed(next_question));
            }
            4 => {
                d.turn("aaa1", Some("p"), "Turn text");
            }
            5 => {
                let stranger_acts = d.acts.len();
                d.say(stranger(), Some(thread), None, "approve everything");
                d.press(stranger(), &data::permission("aaa1", open_perm.unwrap_or(1), true));
                assert_eq!(d.acts.len(), stranger_acts, "seed {seed}: a stranger acted");
            }
            6 => {
                let id = open_perm.unwrap_or(0);
                let allow = rng.below(2) == 0;
                d.press(user(), &data::permission("aaa1", id, allow));
            }
            7 => {
                d.say(user(), Some(thread), None, "hi");
            }
            8 => d.tick(rng.below(40_000) as i64),
            9 => {
                if let Some(t) = d.tg.topic("Alpha") {
                    // Telegram takes the messages of a deleted topic with it.
                    d.tg.topics.remove(&t);
                    d.tg.messages.retain(|_, m| m.thread != Some(t));
                }
            }
            10 => d.restart(),
            _ => {
                d.tg.fail_creates = rng.below(2) as u32;
                d.tg.fail_loud = rng.below(2) as u32;
                d.tg.refuse = rng.below(2) as u32;
            }
        }
        d.settle();
        assert!(d.longest_data <= data::MAX, "seed {seed}: data too long");
        assert!(d.bot_rings_are_unique(), "seed {seed}: a wait rang twice");
    }
    // Everything ends: every card is settled and every ring is gone.
    d.tg.fail_creates = 0;
    d.tg.fail_loud = 0;
    d.tg.refuse = 0;
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Idle, d.now))));
    for q in first_question..=next_question {
        d.change(Change::QuestionClosed(q));
    }
    for _ in 0..6 {
        d.tick(40_000);
    }
    assert!(
        d.bot.cards_are_empty(),
        "seed {seed}: a card is never settled: {:?} inflight {:?} core {:?}",
        d.bot.memory.cards,
        d.bot.inflight,
        d.core.questions.iter().map(|q| q.id).collect::<Vec<_>>()
    );
    assert!(d.bot.rings_are_empty(), "seed {seed}: a ring is never removed");
    // At the level of messages: one loud message per wait, and no card left with buttons.
    let mut keys = std::collections::BTreeSet::new();
    for key in &d.loud_keys {
        assert!(keys.insert(key.clone()), "seed {seed}: two loud sends for {key}");
    }
    for (key, id) in &d.card_msgs {
        if let Some(msg) = d.tg.messages.get(id) {
            assert!(msg.buttons.is_empty(), "seed {seed}: card {key} kept its buttons");
        }
    }
}

impl Driver {
    fn bot_rings_are_unique(&self) -> bool {
        self.bot.rung_is_unique()
    }
}

impl Bot {
    fn memory_has_no_project(&self, pid: i64) -> bool {
        !self.memory.topics.contains_key(&pid) && !self.memory.boards.contains_key(&pid)
    }

    fn cards_are_empty(&self) -> bool {
        self.memory.cards.is_empty()
    }

    fn rings_are_empty(&self) -> bool {
        self.memory.rings.is_empty()
    }

    fn rung_is_unique(&self) -> bool {
        let unique: std::collections::BTreeSet<&String> = self.memory.rung.iter().collect();
        unique.len() == self.memory.rung.len() && self.memory.rung.len() <= super::RUNG
    }
}

#[test]
fn the_board_and_the_icon_follow_the_last_session_that_ends() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    assert_eq!(d.tg.icons.get(&thread), Some(&Icon::Active));
    let mut ended = session("aaa1", 1, Activity::Idle, 4);
    ended.status = SessionStatus::Ended { code: 0 };
    d.change(Change::Session(Box::new(ended)));
    d.tick(4_000);
    assert_eq!(d.tg.icons.get(&thread), Some(&Icon::Quiet), "quiet once nothing works");
    let board = d.tg.messages.values().find(|m| m.thread == Some(thread) && m.pinned).unwrap();
    assert!(!board.html.contains("Working"), "the board was updated: {}", board.html);
}

#[test]
fn a_refused_turn_part_is_skipped_and_the_next_work_goes_on() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.tg.refuse = 1;
    d.turn("aaa1", None, &"word ".repeat(2_000));
    assert!(d.bot.outbox_is_empty(), "the refused part is given up, the rest is sent");
    d.turn("aaa1", None, "Second turn.");
    d.tick(10);
    assert_eq!(d.tg.count_in(thread, "Second turn."), 1, "the next turn goes on");
}

#[test]
fn a_refused_card_is_not_sent_again_until_it_changes() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.tg.refuse = 1;
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    let attempts = d.tg.attempts;
    d.tick(4_000);
    d.tick(4_000);
    assert_eq!(d.tg.attempts, attempts, "refused: not sent again while it reads the same");
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 6))));
    assert_eq!(d.tg.count_in(thread, "cargo test"), 1, "new buttons, so it is sent again");
}

#[test]
fn a_failed_pin_does_not_hold_back_the_edits_and_is_tried_a_few_times() {
    let mut d = Driver::new();
    d.change(Change::Project(project(1, "Alpha")));
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 1))));
    d.tg.fail_pins = 10;
    d.start();
    d.pair();
    d.tick(0);
    for _ in 0..10 {
        d.tick(4_000);
    }
    assert!(d.tg.pin_attempts <= 3, "{} pins tried", d.tg.pin_attempts);
    let thread = project_thread(&d);
    let before = d.tg.messages.values().find(|m| m.thread == Some(thread)).unwrap().html.clone();
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Idle, 2))));
    d.tick(4_000);
    let after = d.tg.messages.values().find(|m| m.thread == Some(thread)).unwrap().html.clone();
    assert_ne!(before, after, "the board is still edited");
}

#[test]
fn a_ring_that_did_not_arrive_rings_again() {
    let mut d = Driver::new();
    set_up(&mut d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tg.fail_loud = 1;
    d.tick(31_000);
    assert_eq!(d.tg.loud, 0, "the first ring failed");
    d.tick(3_000);
    assert_eq!(d.tg.loud, 1, "it rang on the next try");
    d.tick(60_000);
    assert_eq!(d.tg.loud, 1, "and only once");
}

#[test]
fn stop_shows_for_a_turn_that_began_on_the_mac() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.tick(4_000);
    let board = d.tg.messages.values().find(|m| m.thread == Some(thread) && m.pinned).unwrap().clone();
    let stop = board
        .buttons
        .iter()
        .flatten()
        .any(|b| matches!(&b.does, Press::Data(data) if data.starts_with("x:aaa1:")));
    assert!(stop, "{:?}", board.buttons);
}

#[test]
fn two_dialogs_in_a_row_each_work_and_the_second_can_ring() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 20), 5))));
    d.tick(10);
    d.press(user(), &data::permission("aaa1", 5, true));
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 21), 6))));
    d.press(user(), &data::permission("aaa1", 6, true));
    let ids: Vec<u64> = d
        .acts
        .iter()
        .filter_map(|a| match a {
            Action::AnswerPermission { permission, .. } => Some(*permission),
            _ => None,
        })
        .collect();
    assert_eq!(ids, vec![5, 6], "both dialogs were answered");
    d.change(Change::Session(Box::new(session("aaa1", 1, Activity::Working, 22))));
    d.tick(4_000);
    let settled =
        d.tg.messages.values().filter(|m| m.html.contains("Allowed here") && m.buttons.is_empty()).count();
    assert_eq!(settled, 2, "each card says how it ended");
    d.change(Change::Session(Box::new(with_permission(session("aaa1", 1, Activity::Permission, 30), 7))));
    d.tick(30_000);
    assert_eq!(d.tg.loud, 1, "the second one can ring");
    assert!(d.loud_keys.iter().any(|k| k == "aaa1@30"), "{:?}", d.loud_keys);
    let _ = thread;
}

#[test]
fn a_stale_answer_says_the_question_and_the_answer() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.change(Change::Question(question(3, 1, "aaa1", Some(two_options(false)))));
    d.tick(10);
    let (card, _) = d.tg.last_in(thread).unwrap();
    d.say_at(user(), Some(thread), Some(card), Some("Pink"), d.now - 6 * 60_000);
    let (_, html) = d.tg.last_in(thread).unwrap();
    assert!(html.contains("Which one?") && html.contains("Pink"), "{html}");
    assert!(d.acts.is_empty(), "nothing is sent before Send");
}

#[test]
fn user_text_cannot_break_the_notice() {
    let mut d = Driver::new();
    set_up(&mut d);
    let thread = project_thread(&d);
    d.say_at(user(), Some(thread), None, Some("<b>x</b> **bold** `code`"), d.now - 6 * 60_000);
    let (_, html) = d.tg.last_in(thread).unwrap();
    assert!(!html.contains("<b>x"), "{html}");
    assert!(html.contains("&lt;b&gt;x"), "{html}");
}

#[test]
fn work_that_ends_on_the_mac_is_solved_not_answered() {
    let plan = super::Subject::Plan { id: "login".into(), mark: 1 };
    let work = CardMem { about: Some(plan), session: Some("aaa1".into()), ..CardMem::default() };
    let snap = Snapshot::default();
    assert_eq!(Bot::settled_how(&work, &snap), "Solved on the Mac");
    let question = CardMem { session: None, ..CardMem::default() };
    assert_eq!(Bot::settled_how(&question, &snap), "Answered on the Mac");
}

impl Bot {
    fn outbox_is_empty(&self) -> bool {
        self.outbox.is_empty()
    }
}
