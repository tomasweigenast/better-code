//! The threads of the bot.
//!
//! - The bot thread owns the machine (`Bot`), takes the [`Input`]s from one
//!   channel and performs its [`Effect`]s in order. `Save`, and the `Act`s
//!   that are quick, run there; calls go to the workers, so that waiting for Telegram never holds
//!   up an answer to a permission.
//! - The poller keeps the bot connected and long-polls for updates.
//! - What takes a while in the core, such as reading a repository or
//!   committing, has a thread of its own, one at a time.
//! - Two workers do the calls: one for the answers to buttons, which do not
//!   wait, and one for the rest, one at a time.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bc_proto::{Millis, Secret, now};

use crate::api::{Api, Failure, describe};
use crate::bot::Bot;
use crate::{Action, BotInfo, Call, CallError, Config, Effect, Host, Input, Outcome};

/// What the bot thread drives: `Bot` in the app, a script in the tests.
trait Machine: Send + 'static {
    /// The offset of the next message that it was not told about.
    fn offset(&self) -> i64;
    fn handle(&mut self, input: Input, now: Millis) -> Vec<Effect>;
}

impl Machine for Bot {
    fn offset(&self) -> i64 {
        Bot::offset(self)
    }

    fn handle(&mut self, input: Input, now: Millis) -> Vec<Effect> {
        Bot::handle(self, input, now)
    }
}

/// How long a dropped handle waits for its threads before it lets them go.
const STOP_WAIT: Duration = Duration::from_secs(2);
/// How long a waiting thread sleeps before it looks at the stop flag again.
const LOOK: Duration = Duration::from_millis(100);
const TICK: Duration = Duration::from_secs(1);
/// Messages to one chat: a burst of this many, then one a second.
const BURST: f64 = 3.0;
/// How long a 409 keeps the poller waiting: another program uses the bot.
#[cfg(not(test))]
const CONFLICT_WAIT: Duration = Duration::from_secs(10);
#[cfg(test)]
const CONFLICT_WAIT: Duration = Duration::from_millis(300);

/// A bot that runs. Dropping it stops the bot.
pub struct Handle {
    inbox: Sender<Input>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Handle {
    /// Tells the bot something, without waiting. False if it has stopped.
    pub fn send(&self, input: Input) -> bool {
        !self.stop.load(Ordering::SeqCst) && self.inbox.send(input).is_ok()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // A thread cannot wait for itself: when the handle is dropped from a
        // callback of the host, that thread ends by itself, and is detached.
        let me = thread::current().id();
        let until = Instant::now() + STOP_WAIT;
        for thread in self.threads.drain(..) {
            if thread.thread().id() == me {
                continue;
            }
            while !thread.is_finished() && Instant::now() < until {
                thread::sleep(Duration::from_millis(10));
            }
            // A thread that is still busy in the host is detached, not waited for.
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

/// Starts a bot on threads of its own.
pub fn start(config: Config, host: Arc<dyn Host>) -> Result<Handle> {
    let machine = Bot::new(config.saved.as_ref());
    spawn(&config.token, &config.api, machine, host)
}

fn spawn<M: Machine>(token: &Secret, base: &str, machine: M, host: Arc<dyn Host>) -> Result<Handle> {
    let stop = Arc::new(AtomicBool::new(false));
    let api = Api::new(base, &token.0, stop.clone());
    let (inbox, rx) = mpsc::channel::<Input>();
    let (ack, acks) = mpsc::channel::<i64>();
    let (send_tx, send_rx) = mpsc::channel::<Job>();
    let (answer_tx, answer_rx) = mpsc::channel::<Job>();
    let offset = machine.offset();
    // Built first, so that a thread that cannot start stops the others.
    let mut handle = Handle { inbox: inbox.clone(), stop: stop.clone(), threads: Vec::new() };
    {
        let (api, inbox, host) = (api.clone(), inbox.clone(), host.clone());
        let poller = thread::Builder::new()
            .name("bc-telegram-poll".into())
            .spawn(move || Poller::new(&api, &inbox, &acks, host.as_ref(), offset).run())
            .context("could not start the Telegram poller")?;
        handle.threads.push(poller);
    }
    for (name, jobs) in [("bc-telegram-send", send_rx), ("bc-telegram-answer", answer_rx)] {
        let (api, inbox) = (api.clone(), inbox.clone());
        let worker = thread::Builder::new()
            .name(name.into())
            .spawn(move || work(&api, &jobs, &inbox))
            .with_context(|| format!("could not start {name}"))?;
        handle.threads.push(worker);
    }
    let (slow_tx, slow_rx) = mpsc::channel::<(u64, Action)>();
    {
        let (api, inbox, host) = (api.clone(), inbox.clone(), host.clone());
        let slow = thread::Builder::new()
            .name("bc-telegram-act".into())
            .spawn(move || {
                while let Some((tag, action)) = wait_for(&api, &slow_rx) {
                    if inbox.send(Input::Acted { tag, result: host.act(&action) }).is_err() {
                        return;
                    }
                }
            })
            .context("could not start bc-telegram-act")?;
        handle.threads.push(slow);
    }
    let core = Core {
        machine,
        host,
        inbox,
        ack,
        stop,
        queue: Queue::default(),
        send_tx,
        answer_tx,
        slow_tx,
        sending: None,
        answering: None,
    };
    let bot = thread::Builder::new()
        .name("bc-telegram-bot".into())
        .spawn(move || core.run(rx))
        .context("could not start the Telegram bot")?;
    handle.threads.push(bot);
    Ok(handle)
}

/// A call on its way to a worker.
struct Job {
    tag: u64,
    chat: i64,
    call: Call,
}

/// What the bot thread keeps: the calls waiting for a worker.
#[derive(Default)]
struct Queue {
    /// In order. Calls of one chat keep their order.
    waiting: VecDeque<Job>,
    /// Answers to buttons: they go ahead of the messages.
    answers: VecDeque<Job>,
    buckets: HashMap<i64, Bucket>,
}

impl Queue {
    /// Adds a call. An edit of a message that is still waiting is replaced
    /// by this one, in its place: the tag of the replaced call is returned.
    fn push(&mut self, job: Job) -> Option<u64> {
        if matches!(job.call, Call::AnswerButton { .. }) {
            self.answers.push_back(job);
            return None;
        }
        if let Call::Edit { message, .. } = job.call {
            let same = self.waiting.iter_mut().find(|old| {
                old.chat == job.chat && matches!(old.call, Call::Edit { message: m, .. } if m == message)
            });
            if let Some(old) = same {
                let replaced = old.tag;
                *old = job;
                return Some(replaced);
            }
        }
        self.waiting.push_back(job);
        None
    }

    /// The first call that may go now. Only the first waiting call of each
    /// chat is looked at, so that the calls of one chat keep their order.
    fn next_ready(&mut self, now: Instant) -> Option<Job> {
        let mut seen = HashSet::new();
        let pick = self.waiting.iter().position(|job| {
            let bucket = self.buckets.entry(job.chat).or_insert_with(|| Bucket::new(now));
            seen.insert(job.chat) && bucket.has_token(now)
        })?;
        let job = self.waiting.remove(pick)?;
        if let Some(bucket) = self.buckets.get_mut(&job.chat) {
            bucket.spend();
        }
        Some(job)
    }
}

/// The messages one chat may still send: a token a second, [`BURST`] at most.
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn new(now: Instant) -> Self {
        Self { tokens: BURST, at: now }
    }

    fn has_token(&mut self, now: Instant) -> bool {
        let earned = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + earned).min(BURST);
        self.at = now;
        self.tokens >= 1.0
    }

    fn spend(&mut self) {
        self.tokens -= 1.0;
    }
}

/// The bot thread.
struct Core<M> {
    machine: M,
    host: Arc<dyn Host>,
    inbox: Sender<Input>,
    /// Tells the poller the offset after the items it gave.
    ack: Sender<i64>,
    stop: Arc<AtomicBool>,
    queue: Queue,
    send_tx: Sender<Job>,
    answer_tx: Sender<Job>,
    /// The acts that take a while.
    slow_tx: Sender<(u64, Action)>,
    /// The tag of the call that each worker does now.
    sending: Option<u64>,
    answering: Option<u64>,
}

impl<M: Machine> Core<M> {
    fn run(mut self, rx: Receiver<Input>) {
        let mut ticked = Instant::now();
        while !self.stop.load(Ordering::SeqCst) {
            match rx.recv_timeout(LOOK) {
                Ok(input) => self.input(input),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if ticked.elapsed() >= TICK {
                ticked = Instant::now();
                self.input(Input::Tick);
            }
            self.dispatch();
        }
    }

    fn input(&mut self, input: Input) {
        if let Input::Done { tag, .. } = &input {
            // The worker that did this call is free again.
            if self.sending == Some(*tag) {
                self.sending = None;
            }
            if self.answering == Some(*tag) {
                self.answering = None;
            }
        }
        let incoming = matches!(input, Input::Incoming { .. });
        let effects = self.machine.handle(input, now());
        self.perform(effects);
        if incoming {
            // The poller asks for more only now that the items are taken.
            let _ = self.ack.send(self.machine.offset());
        }
    }

    fn perform(&mut self, effects: Vec<Effect>) {
        // Acts after a Save that failed are not done: what was not saved
        // would be done again after a restart.
        let mut saved = true;
        for effect in effects {
            if self.stop.load(Ordering::SeqCst) {
                return;
            }
            match effect {
                Effect::Call { tag, chat, call } => {
                    if let Some(replaced) = self.queue.push(Job { tag, chat, call }) {
                        // Only the last edit of a message counts: the replaced one is done.
                        let _ = self.inbox.send(Input::Done { tag: replaced, result: Ok(Outcome::Ok) });
                    }
                }
                Effect::Act { tag, action } if saved && action.is_slow() => {
                    if let Err(mpsc::SendError((tag, _))) = self.slow_tx.send((tag, action)) {
                        let result = Err("not done: the bot is stopping".to_owned());
                        let _ = self.inbox.send(Input::Acted { tag, result });
                    }
                }
                Effect::Act { tag, action } => {
                    let result = if saved {
                        self.host.act(&action)
                    } else {
                        Err("not done: the bot could not save its state".to_owned())
                    };
                    let _ = self.inbox.send(Input::Acted { tag, result });
                }
                Effect::Save(value) => {
                    if let Err(error) = self.host.save(&value) {
                        saved = false;
                        self.host.log(&format!("the bot could not save its state: {error}"));
                    }
                }
                Effect::Status(status) => self.host.status(status),
            }
        }
    }

    /// Gives a free worker the next call that may go.
    fn dispatch(&mut self) {
        if self.answering.is_none()
            && let Some(job) = self.queue.answers.pop_front()
        {
            self.answering = Some(job.tag);
            let _ = self.answer_tx.send(job);
        }
        if self.sending.is_none()
            && let Some(job) = self.queue.next_ready(Instant::now())
        {
            self.sending = Some(job.tag);
            let _ = self.send_tx.send(job);
        }
    }
}

/// Does calls one at a time, and gives each result back as an [`Input::Done`].
fn work(api: &Api, jobs: &Receiver<Job>, inbox: &Sender<Input>) {
    loop {
        let Some(job) = wait_for(api, jobs) else { return };
        let result: Result<Outcome, CallError> = api.perform(job.chat, &job.call);
        if inbox.send(Input::Done { tag: job.tag, result }).is_err() {
            return;
        }
    }
}

/// Waits for a value of a channel. None when the client stops, or the other end is gone.
fn wait_for<T>(api: &Api, rx: &Receiver<T>) -> Option<T> {
    loop {
        match rx.recv_timeout(LOOK) {
            Ok(value) => return Some(value),
            Err(RecvTimeoutError::Timeout) => {
                if api.stopped() {
                    return None;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

/// The poller: keeps the bot connected to Telegram, and long-polls.
struct Poller<'a> {
    api: &'a Api,
    inbox: &'a Sender<Input>,
    /// The offsets that the bot took: the poller asks for the next after them.
    acks: &'a Receiver<i64>,
    host: &'a dyn Host,
    offset: i64,
    /// Whether the bot was told that Telegram cannot be reached.
    lost: bool,
    wait: Backoff,
}

/// Why the poller stops asking, or starts again.
enum Flow {
    Quit,
    Reconnect(String),
}

/// Why the bot cannot connect.
enum Connect {
    Stopped,
    /// Waiting does not help: the token is wrong.
    Refused(String),
    /// Waiting may help: the network, Telegram or the answers are bad.
    Unreachable(String),
}

impl<'a> Poller<'a> {
    fn new(
        api: &'a Api,
        inbox: &'a Sender<Input>,
        acks: &'a Receiver<i64>,
        host: &'a dyn Host,
        offset: i64,
    ) -> Self {
        Self { api, inbox, acks, host, offset, lost: false, wait: Backoff::default() }
    }

    fn run(mut self) {
        loop {
            let info = match connect(self.api, self.host) {
                Ok(info) => info,
                Err(Connect::Stopped) => return,
                Err(Connect::Refused(reason)) => {
                    let _ = self.inbox.send(Input::Lost { reason, fatal: true });
                    return;
                }
                Err(Connect::Unreachable(reason)) => {
                    self.report(reason);
                    if self.api.sleep(self.wait.next()).is_err() {
                        return;
                    }
                    continue;
                }
            };
            self.wait.reset();
            self.lost = false;
            if self.inbox.send(Input::Connected(info.clone())).is_err() {
                return;
            }
            match self.updates(&info) {
                Flow::Quit => return,
                Flow::Reconnect(reason) => {
                    self.report(reason);
                    if self.api.sleep(self.wait.next()).is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// Long-polls until it must reconnect or quit.
    fn updates(&mut self, info: &BotInfo) -> Flow {
        loop {
            match self.api.get_updates(self.offset) {
                Ok((items, next)) => {
                    self.wait.reset();
                    if std::mem::take(&mut self.lost)
                        && self.inbox.send(Input::Connected(info.clone())).is_err()
                    {
                        return Flow::Quit;
                    }
                    if let Some(next) = next {
                        if self.inbox.send(Input::Incoming { items, next }).is_err() {
                            return Flow::Quit;
                        }
                        // Only after the bot took the items: a restart before that asks for them again.
                        let Some(acked) = wait_for(self.api, self.acks) else {
                            return Flow::Quit;
                        };
                        self.offset = next.max(acked);
                    }
                }
                Err(Failure::Stopped) => return Flow::Quit,
                Err(Failure::Telegram { status: 401 | 404, .. }) => {
                    let reason = "Telegram does not accept the token".to_owned();
                    let _ = self.inbox.send(Input::Lost { reason, fatal: true });
                    return Flow::Quit;
                }
                Err(Failure::Telegram { status: 409, .. }) => {
                    // Another program polls the bot, or a webhook is set: retry slowly, and say so.
                    self.report("another program uses this bot: retrying".to_owned());
                    if self.api.sleep(CONFLICT_WAIT).is_err() {
                        return Flow::Quit;
                    }
                }
                Err(Failure::Telegram { status: 429, retry_after, .. }) => {
                    if self.api.sleep(Duration::from_secs(retry_after.unwrap_or(5))).is_err() {
                        return Flow::Quit;
                    }
                }
                Err(other) => return Flow::Reconnect(describe(&other)),
            }
        }
    }

    /// Tells the bot that Telegram cannot be reached: once for each time it is lost.
    fn report(&mut self, reason: String) {
        if !self.lost {
            self.lost = true;
            // Connecting says nothing of why: the log does. The reason has no token.
            self.host.log(&format!("Telegram cannot be reached, retrying: {reason}"));
            let _ = self.inbox.send(Input::Lost { reason, fatal: false });
        }
    }
}

/// Checks that the token works, and that the bot can take topics.
fn connect(api: &Api, host: &dyn Host) -> Result<BotInfo, Connect> {
    let mut info = api.get_me().map_err(classify)?;
    api.delete_webhook().map_err(classify)?;
    if !info.topics {
        // If this does not take, the bot says that topics are off: it goes on.
        match api.enable_topics() {
            Ok(()) => {}
            Err(Failure::Stopped) => return Err(Connect::Stopped),
            Err(other) => host.log(&format!("could not turn on topics: {}", describe(&other))),
        }
        info = api.get_me().map_err(classify)?;
    }
    Ok(info)
}

fn classify(failure: Failure) -> Connect {
    match failure {
        Failure::Stopped => Connect::Stopped,
        Failure::Telegram { status: 401 | 404, .. } => {
            Connect::Refused("Telegram does not accept the token".to_owned())
        }
        other => Connect::Unreachable(describe(&other)),
    }
}

/// 1, 2, 4... seconds, 30 at most.
#[derive(Default)]
struct Backoff(u32);

impl Backoff {
    fn next(&mut self) -> Duration {
        let secs = 1u64 << self.0.min(5);
        self.0 = self.0.saturating_add(1);
        Duration::from_secs(secs.min(30))
    }

    fn reset(&mut self) {
        self.0 = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, Reply, text_update};
    use crate::{Button, Buttons, Got, Icon, Look, Press};
    use bc_proto::TelegramStatus;
    use serde_json::Value;
    use serde_json::json;
    use std::sync::Mutex;

    const TOKEN: &str = "123456:TEST-token_abc";

    /// A host that keeps what the bot did.
    #[derive(Default)]
    struct Recorder {
        acts: Mutex<Vec<Action>>,
        saves: Mutex<Vec<Value>>,
        logs: Mutex<Vec<String>>,
        save_fails: AtomicBool,
        /// While set, what is slow in the core does not end.
        stuck: AtomicBool,
    }

    impl Host for Recorder {
        fn act(&self, action: &Action) -> Result<Got, String> {
            while action.is_slow() && self.stuck.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(5));
            }
            self.acts.lock().expect("acts").push(action.clone());
            Ok(Got::Ok)
        }

        fn save(&self, saved: &Value) -> Result<(), String> {
            if self.save_fails.load(Ordering::SeqCst) {
                return Err("disk full".to_owned());
            }
            self.saves.lock().expect("saves").push(saved.clone());
            Ok(())
        }

        fn status(&self, _status: TelegramStatus) {}

        fn log(&self, text: &str) {
            self.logs.lock().expect("logs").push(text.to_owned());
        }
    }

    /// A machine that answers each input with what `react` says, and keeps every input.
    struct Script {
        seen: Arc<Mutex<Vec<Input>>>,
        react: React,
        offset: i64,
    }

    type React = Box<dyn FnMut(&Input) -> Vec<Effect> + Send>;

    impl Machine for Script {
        fn offset(&self) -> i64 {
            self.offset
        }

        fn handle(&mut self, input: Input, _now: Millis) -> Vec<Effect> {
            if let Input::Incoming { next, .. } = &input {
                self.offset = *next;
            }
            let effects = (self.react)(&input);
            self.seen.lock().expect("seen").push(input);
            effects
        }
    }

    type Seen = Arc<Mutex<Vec<Input>>>;

    fn run(
        fake: &Fake,
        host: Arc<Recorder>,
        react: impl FnMut(&Input) -> Vec<Effect> + Send + 'static,
    ) -> (Handle, Seen) {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let machine = Script { seen: seen.clone(), react: Box::new(react), offset: 0 };
        let host: Arc<dyn Host> = host;
        let token = Secret(TOKEN.to_owned());
        let handle = spawn(&token, &fake.url(), machine, host).expect("the bot starts");
        (handle, seen)
    }

    /// Waits until the bot has seen an input that `what` picks, at most `timeout`.
    fn seen_within(seen: &Seen, timeout: Duration, what: impl Fn(&Input) -> bool) -> bool {
        let until = Instant::now() + timeout;
        while Instant::now() < until {
            if seen.lock().expect("seen").iter().any(&what) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        seen.lock().expect("seen").iter().any(what)
    }

    fn count_lost(seen: &Seen) -> usize {
        seen.lock().expect("seen").iter().filter(|i| matches!(i, Input::Lost { .. })).count()
    }

    fn send(tag: u64, html: &str) -> Effect {
        let call = Call::Send {
            topic: None,
            reply_to: None,
            html: html.to_owned(),
            buttons: Buttons::new(),
            silent: false,
        };
        Effect::Call { tag, chat: 42, call }
    }

    fn edit(tag: u64, message: i64, html: &str) -> Effect {
        let call = Call::Edit { message, html: html.to_owned(), buttons: Buttons::new() };
        Effect::Call { tag, chat: 42, call }
    }

    fn is_connected(input: &Input) -> bool {
        matches!(input, Input::Connected(_))
    }

    #[test]
    fn calls_keep_their_order_and_a_waiting_edit_is_replaced() {
        let fake = Fake::start(TOKEN);
        let host = Arc::new(Recorder::default());
        let mut sent = false;
        let (handle, seen) = run(&fake, host, move |input| {
            if !is_connected(input) || std::mem::replace(&mut sent, true) {
                return vec![];
            }
            // The edits are queued behind the first send: v1 is replaced by v2.
            vec![send(1, "first"), edit(2, 7, "v1"), edit(3, 7, "v2"), send(4, "second")]
        });
        assert!(seen_within(&seen, Duration::from_secs(5), |i| matches!(i, Input::Done { tag: 4, .. })));
        drop(handle);

        let methods: Vec<String> = fake
            .requests()
            .into_iter()
            .map(|r| r.method)
            .filter(|m| matches!(m.as_str(), "sendMessage" | "editMessageText"))
            .collect();
        assert_eq!(methods, ["sendMessage", "editMessageText", "sendMessage"]);
        let edited = fake.calls("editMessageText");
        assert_eq!(edited[0].body["text"], "v2");
        // The replaced edit is done as well, and it is done with Ok.
        let replaced_ok = seen
            .lock()
            .expect("seen")
            .iter()
            .any(|i| matches!(i, Input::Done { tag: 2, result: Ok(Outcome::Ok) }));
        assert!(replaced_ok);
    }

    #[test]
    fn a_failed_save_does_not_do_the_acts_after_it() {
        let fake = Fake::start(TOKEN);
        let host = Arc::new(Recorder::default());
        host.save_fails.store(true, Ordering::SeqCst);
        let action = Action::Interrupt { session: "s1".to_owned(), since: 1 };
        let react_action = action.clone();
        let (handle, seen) = run(&fake, host.clone(), move |input| match input {
            Input::Incoming { next, .. } => vec![
                Effect::Save(json!({ "offset": next })),
                Effect::Act { tag: 9, action: react_action.clone() },
            ],
            _ => vec![],
        });
        fake.push_update(text_update(5, 1, "stop"));
        assert!(seen_within(&seen, Duration::from_secs(5), |i| {
            matches!(i, Input::Acted { tag: 9, result: Err(_) })
        }));
        // The update is confirmed anyway: the next poll asks for what comes after it.
        assert!(fake.wait_for("getUpdates", 2, Duration::from_secs(5)));
        drop(handle);
        assert!(host.acts.lock().expect("acts").is_empty(), "the act must not run");
        assert_eq!(fake.calls("getUpdates")[1].body["offset"], 6);
    }

    #[test]
    fn a_slow_act_does_not_hold_back_the_others() {
        let fake = Fake::start(TOKEN);
        let host = Arc::new(Recorder::default());
        host.stuck.store(true, Ordering::SeqCst);
        let (handle, seen) = run(&fake, host.clone(), |input| match input {
            Input::Incoming { .. } => vec![
                Effect::Act { tag: 1, action: Action::ReadDiff { flow: "a".into(), revision: 1 } },
                Effect::Act { tag: 2, action: Action::Backends },
            ],
            _ => vec![],
        });
        fake.push_update(text_update(5, 1, "go"));
        let acted = |tag: u64| move |i: &Input| matches!(i, Input::Acted { tag: t, .. } if *t == tag);
        assert!(seen_within(&seen, Duration::from_secs(5), acted(2)));
        assert!(!seen.lock().expect("seen").iter().any(acted(1)));
        host.stuck.store(false, Ordering::SeqCst);
        assert!(seen_within(&seen, Duration::from_secs(5), acted(1)));
        drop(handle);
    }

    #[test]
    fn an_update_reaches_the_bot_and_the_offset_moves_on() {
        let fake = Fake::start(TOKEN);
        let host = Arc::new(Recorder::default());
        let (handle, seen) = run(&fake, host, |_| vec![]);
        fake.push_update(text_update(10, 3, "hello"));
        let got = seen_within(&seen, Duration::from_secs(5), |i| match i {
            Input::Incoming { items, next } => items.len() == 1 && *next == 11,
            _ => false,
        });
        assert!(got);
        assert!(fake.wait_for("getUpdates", 2, Duration::from_secs(5)));
        drop(handle);
        assert_eq!(fake.calls("getUpdates")[0].body["offset"], 0);
        assert_eq!(fake.calls("getUpdates")[1].body["offset"], 11);
    }

    #[test]
    fn a_stop_is_prompt_in_the_middle_of_a_long_poll() {
        let fake = Fake::start(TOKEN);
        fake.set_poll_hold(Duration::from_secs(50));
        let (handle, _seen) = run(&fake, Arc::new(Recorder::default()), |_| vec![]);
        assert!(fake.wait_for("getUpdates", 1, Duration::from_secs(5)));
        let stopping = Instant::now();
        drop(handle);
        assert!(stopping.elapsed() < Duration::from_secs(2), "took {:?}", stopping.elapsed());
    }

    #[test]
    fn messages_of_one_chat_are_paced_to_a_burst_then_a_second() {
        let fake = Fake::start(TOKEN);
        let host = Arc::new(Recorder::default());
        let mut sent = false;
        let (handle, seen) = run(&fake, host, move |input| {
            if !is_connected(input) || std::mem::replace(&mut sent, true) {
                return vec![];
            }
            (1..=5).map(|tag| send(tag, &format!("m{tag}"))).collect()
        });
        assert!(seen_within(&seen, Duration::from_secs(8), |i| matches!(i, Input::Done { tag: 5, .. })));
        drop(handle);
        let times: Vec<Instant> = fake.calls("sendMessage").iter().map(|r| r.at).collect();
        assert_eq!(times.len(), 5);
        // Three at once, then one a second.
        assert!(times[3].duration_since(times[0]) >= Duration::from_millis(900));
        assert!(times[4].duration_since(times[0]) >= Duration::from_millis(1900));
    }

    #[test]
    fn a_lost_network_is_said_once_and_the_bot_is_connected_again() {
        let fake = Fake::start(TOKEN);
        fake.set_down(true);
        let host = Arc::new(Recorder::default());
        let (handle, seen) = run(&fake, host, |_| vec![]);
        assert!(seen_within(&seen, Duration::from_secs(5), |i| matches!(
            i,
            Input::Lost { fatal: false, .. }
        )));
        // Retries go on while it is down, and each time it fails again: still one notice.
        thread::sleep(Duration::from_millis(1200));
        assert_eq!(count_lost(&seen), 1);
        fake.set_down(false);
        assert!(seen_within(&seen, Duration::from_secs(8), is_connected));
        drop(handle);
    }

    #[test]
    fn a_wrong_token_is_fatal_and_the_token_is_not_said() {
        let fake = Fake::start(TOKEN);
        fake.script("getMe", Reply::error(401, "Unauthorized: bad token 123456:TEST-token_abc"));
        let host = Arc::new(Recorder::default());
        let (handle, seen) = run(&fake, host.clone(), |_| vec![]);
        assert!(seen_within(&seen, Duration::from_secs(5), |i| matches!(i, Input::Lost { fatal: true, .. })));
        thread::sleep(Duration::from_millis(300));
        drop(handle);
        assert_eq!(fake.count("getMe"), 1, "a fatal error is not retried");
        let said: Vec<String> = seen
            .lock()
            .expect("seen")
            .iter()
            .filter_map(|i| match i {
                Input::Lost { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .collect();
        assert!(said.iter().all(|r| !r.contains(TOKEN) && !r.contains("TEST-token")), "{said:?}");
        assert!(host.logs.lock().expect("logs").iter().all(|l| !l.contains("TEST-token")));
    }

    #[test]
    fn a_conflict_is_said_once_and_polling_goes_on() {
        let fake = Fake::start(TOKEN);
        fake.script("getUpdates", Reply::error(409, "Conflict: terminated by other getUpdates request"));
        let (handle, seen) = run(&fake, Arc::new(Recorder::default()), |_| vec![]);
        assert!(seen_within(&seen, Duration::from_secs(5), |i| matches!(
            i,
            Input::Lost { fatal: false, .. }
        )));
        assert!(fake.wait_for("getUpdates", 3, Duration::from_secs(5)));
        // Once the other program is gone, the bot says it is connected again.
        assert!(seen_within(&seen, Duration::from_secs(5), is_connected));
        drop(handle);
        assert_eq!(count_lost(&seen), 1);
    }

    #[test]
    fn topics_are_turned_on_when_they_are_off() {
        let fake = Fake::start(TOKEN);
        fake.set_me(
            json!({ "id": 7, "is_bot": true, "username": "bcode_test_bot", "has_topics_enabled": false }),
        );
        let (handle, seen) = run(&fake, Arc::new(Recorder::default()), |_| vec![]);
        assert!(seen_within(&seen, Duration::from_secs(5), is_connected));
        drop(handle);
        let settings = fake.calls("setMySettings");
        assert_eq!(settings.len(), 1);
        assert_eq!(settings[0].body["has_topics_enabled"], true);
        assert_eq!(fake.count("deleteWebhook"), 1);
    }

    #[test]
    fn button_icons_and_styles_are_sent_as_telegram_takes_them() {
        // The buttons of a message go with it, with their style.
        let fake = Fake::start(TOKEN);
        let buttons: Buttons = vec![vec![
            Button { text: "Yes".into(), does: Press::Data("ok".into()), look: Look::Good },
            Button { text: "No".into(), does: Press::Data("no".into()), look: Look::Bad },
        ]];
        let call = Call::CreateTopic { name: "proj".into(), icon: Icon::Active };
        let mut sent = false;
        let (handle, seen) = run(&fake, Arc::new(Recorder::default()), move |input| {
            if !is_connected(input) || std::mem::replace(&mut sent, true) {
                return vec![];
            }
            let send = Call::Send {
                topic: Some(5),
                reply_to: None,
                html: "hi".into(),
                buttons: buttons.clone(),
                silent: true,
            };
            vec![
                Effect::Call { tag: 1, chat: 42, call: call.clone() },
                Effect::Call { tag: 2, chat: 42, call: send },
            ]
        });
        assert!(seen_within(&seen, Duration::from_secs(5), |i| matches!(i, Input::Done { tag: 2, .. })));
        drop(handle);
        let topic = fake.calls("createForumTopic");
        assert_eq!(topic[0].body["icon_custom_emoji_id"], "icon-fire");
        let message = fake.calls("sendMessage");
        assert_eq!(message[0].body["message_thread_id"], 5);
        assert_eq!(message[0].body["disable_notification"], true);
        assert_eq!(message[0].body["reply_markup"]["inline_keyboard"][0][0]["style"], "success");
        assert_eq!(message[0].body["reply_markup"]["inline_keyboard"][0][1]["style"], "danger");
    }
}
