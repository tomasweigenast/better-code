//! The Telegram remote control inside the core: the token, the pairing, and
//! the bot that runs. The bot decides what to do (`bc-telegram`); this file
//! does what it asks, with the same checks as the app.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{
    AgentChoice, Change, Millis, Origin, PermissionAnswer, Reply, Secret, TelegramAction, TelegramPairing,
    TelegramState, TelegramStatus, now,
};
use bc_telegram::{Action, Config, Got, Handle, Host, Input, Turn};
use parking_lot::Mutex;
use serde_json::Value;

use crate::core::Presence;
use crate::{Core, log};

/// The file with the token. Only its user may read it.
const TOKEN_FILE: &str = "telegram.token";
/// The setting with the memory of the bot. Never exported.
const MEMORY: &str = "telegram.memory";
/// How long a code makes its sender the user.
const PAIRING_FOR: Millis = 10 * 60 * 1000;
/// How long a feeding thread waits before it looks again at whether it should stop.
const LOOK: Duration = Duration::from_millis(100);

/// The remote control of one core. Requests are serialized by `requests`; the
/// bot's callbacks take only `memory`, so that stopping a bot never waits on one.
#[derive(Default)]
pub(crate) struct Service {
    /// Held by a request for all of it, so that two of them do not interleave.
    requests: Mutex<()>,
    /// Held while the memory of the bot is read or written. A bot that was
    /// stopped must not write it again after a removal.
    memory: Mutex<()>,
    /// The bot that runs, if there is one.
    running: Mutex<Option<Running>>,
    /// Keeps the core from ending by itself while there is a token. It is a
    /// client for as long as it is held, so it is released when the bot stops.
    presence: Mutex<Option<Presence>>,
}

struct Running {
    handle: Arc<Handle>,
    /// False once the bot is being stopped: then its callbacks do nothing and
    /// its feeding threads end.
    active: Arc<AtomicBool>,
}

/// What the bot asks of the core. It holds the core weakly: the core holds the
/// bot, so a strong reference would keep both alive for ever.
struct Link {
    core: Weak<Core>,
    active: Arc<AtomicBool>,
}

impl Link {
    fn core(&self) -> Result<Arc<Core>, String> {
        self.core.upgrade().ok_or_else(|| "the core is stopping".to_owned())
    }

    fn live(&self) -> Result<(), String> {
        if self.active.load(Ordering::SeqCst) { Ok(()) } else { Err("the remote control is off".into()) }
    }
}

impl Host for Link {
    fn act(&self, action: &Action) -> Result<Got, String> {
        self.live()?;
        self.core()?.remote_act(action).map_err(|e| format!("{e:#}"))
    }

    fn save(&self, saved: &Value) -> Result<(), String> {
        let core = self.core()?;
        let _memory = core.telegram.memory.lock();
        self.live()?;
        core.store.set_setting(MEMORY, Some(saved)).map_err(|e| format!("{e:#}"))
    }

    fn status(&self, status: TelegramStatus) {
        let Ok(core) = self.core() else { return };
        // Checked under the state lock, so that a removal cannot be overwritten.
        let mut state = core.state();
        if self.active.load(Ordering::SeqCst) && state.snapshot.telegram != status {
            core.publish(&mut state, Change::Telegram(status));
        }
    }

    fn log(&self, text: &str) {
        log!("telegram: {text}");
    }
}

impl Core {
    /// Does what the user asks from Telegram, with the same checks as for the
    /// app: each one is looked at again, against what there is now.
    ///
    /// The origin is the one of the app, a user outside of any session: the bot
    /// has already checked that the linked account wrote it, in its private
    /// chat. It is made here, so that nothing that comes from Telegram can say
    /// who it is; and it does not name the session that the work is of, because
    /// that is how Claude is told apart from the user.
    fn remote_act(self: &Arc<Self>, action: &Action) -> Result<Got> {
        let user = Origin::default();
        match action {
            Action::Say { session, text } => self.remote_say(session, text)?,
            Action::AnswerPermission { session, permission, allow } => {
                // Never "always": the bot can only say yes once.
                let answer = if *allow { PermissionAnswer::Allow } else { PermissionAnswer::Deny };
                self.answer_permission(session, *permission, answer)?;
            }
            Action::AnswerQuestion { question, answer } => self.answer(*question, answer)?,
            Action::Interrupt { session, since } => self.interrupt(session, *since)?,
            Action::ReadScreen { session } => return Ok(Got::Screen(self.remote_screen(session)?)),
            Action::Command { session, conversation, command } => {
                self.remote_command(session, conversation.as_deref(), command)?;
            }
            Action::DecideChecks { flow, revision, how } => {
                self.decide_checks(&user, flow, *revision, *how)?;
            }
            Action::ReadDiff { flow, revision } => {
                return Ok(Got::Diff(self.approval_diff(flow, *revision)?));
            }
            Action::Approve { flow, revision, commits } => {
                self.approve_flow(&user, flow, *revision, commits.clone())?;
            }
            Action::Reject { flow, revision, feedback } => {
                self.only_user(&user)?;
                self.reject(flow, *revision, feedback)?;
            }
            Action::StartPlan { plan, mark } => self.start_plan(&user, plan, Some(*mark))?,
            Action::RetryPlan { plan, stage, mark } => {
                self.retry_plan(&user, plan, stage.as_deref(), Some(*mark))?;
            }
            Action::StopAgent { agent, stalled_at } => self.stop_stalled(agent, *stalled_at)?,
            Action::SwitchAgent { agent, stalled_at, backend } => {
                let choice = AgentChoice { backend: Some(backend.clone()), ..AgentChoice::default() };
                self.switch_agent(agent, choice, Some(*stalled_at))?;
            }
            Action::Backends => {
                let names = self.backends()?.into_iter().map(|backend| backend.name);
                return Ok(Got::Backends(names.collect()));
            }
        }
        Ok(Got::Ok)
    }

    /// At start: if there is a token, the bot runs. Without one, nothing does.
    pub(crate) fn start_telegram(self: &Arc<Self>) {
        let _request = self.telegram.requests.lock();
        match read_token(&self.config.home.join(TOKEN_FILE)) {
            Ok(None) => {}
            Ok(Some(token)) => {
                // Held even if the bot cannot start: the user is still to be asked.
                self.hold();
                match self.store.setting(MEMORY) {
                    Ok(saved) => self.start_bot(token, saved),
                    Err(e) => self.fail(format!("{e:#}")),
                }
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    /// On close, before the terminals are killed: the bot stops, so that it
    /// says nothing about them, and the core can end.
    pub(crate) fn stop_telegram(&self) {
        let _request = self.telegram.requests.lock();
        self.stop_bot();
        self.release();
    }

    /// Only for the user. Each action is a request of its own.
    pub(crate) fn telegram_request(
        self: &Arc<Self>,
        origin: &Origin,
        action: TelegramAction,
    ) -> Result<Reply> {
        self.only_user(origin)?;
        let _request = self.telegram.requests.lock();
        Ok(match action {
            TelegramAction::SetToken { token } => {
                self.set_token(&token.0)?;
                Reply::Ok
            }
            TelegramAction::Pair => Reply::TelegramPairing(self.pair()?),
            TelegramAction::Remove => {
                self.remove_telegram()?;
                Reply::Ok
            }
        })
    }

    /// Replaces the token. The bot forgets its user and its topics: they were
    /// the ones of the other bot.
    fn set_token(self: &Arc<Self>, given: &str) -> Result<()> {
        let token = given.trim();
        ensure!(
            looks_like_token(token),
            "that is not a bot token: BotFather gives one like 123456789:AA…, with digits, a colon, \
             and at least 30 letters, digits, _ or -. Copy it again, without spaces"
        );
        self.stop_bot();
        let path = self.config.home.join(TOKEN_FILE);
        // The user first: a crash in between must not leave the new bot obeying the old one.
        let prepared = self.forget_memory().and_then(|()| write_token(&path, token));
        if let Err(e) = prepared {
            self.fail("the token could not be saved".into());
            return Err(e.context("the token could not be saved"));
        }
        self.run_with(Secret(token.to_owned()), None);
        Ok(())
    }

    /// A code that makes its sender the user, for ten minutes. The bot must be
    /// running, and must know its own name, so that the link can be made.
    fn pair(&self) -> Result<TelegramPairing> {
        let status = self.state().snapshot.telegram.clone();
        let running = self.telegram.running.lock();
        let Some(running) = running.as_ref() else { bail!("there is no bot: send its token first") };
        let Some(bot) = status.bot else { bail!("the bot is not answering yet: wait a moment") };
        // 122 random bits, in characters that a /start parameter takes.
        let code = uuid::Uuid::new_v4().simple().to_string();
        let until = now() + PAIRING_FOR;
        let link = format!("https://t.me/{bot}?start={code}");
        let sent = running.handle.send(Input::Pairing { code: Secret(code.clone()), until });
        ensure!(sent, "the bot has stopped");
        Ok(TelegramPairing { code: Secret(code), link: Secret(link), until })
    }

    /// Stops the bot, and forgets the token, the user and the topics. What is
    /// in Telegram stays.
    fn remove_telegram(&self) -> Result<()> {
        self.stop_bot();
        let result = remove_if_there(&self.config.home.join(TOKEN_FILE)).and_then(|()| self.forget_memory());
        self.release();
        match result {
            Ok(()) => {
                self.publish_status(TelegramStatus::default());
                Ok(())
            }
            Err(e) => {
                self.fail("the token could not be removed".into());
                Err(e.context("the token could not be removed"))
            }
        }
    }

    /// Starts the bot with `token`, from its `saved` memory. The core is kept
    /// from ending while there is a token.
    fn run_with(self: &Arc<Self>, token: Secret, saved: Option<Value>) {
        self.hold();
        self.start_bot(token, saved);
    }

    /// While there is a token, the core is not ended for being idle.
    fn hold(self: &Arc<Self>) {
        let mut presence = self.telegram.presence.lock();
        if presence.is_none() {
            *presence = Some(self.enter());
        }
    }

    fn start_bot(self: &Arc<Self>, token: Secret, saved: Option<Value>) {
        self.publish_status(TelegramStatus { state: TelegramState::Connecting, ..Default::default() });
        let active = Arc::new(AtomicBool::new(true));
        let host = Arc::new(Link { core: Arc::downgrade(self), active: Arc::clone(&active) });
        let config = Config { token, api: self.config.telegram_api.clone(), saved };
        let handle = match bc_telegram::start(config, host) {
            Ok(handle) => Arc::new(handle),
            Err(e) => return self.fail(format!("{e:#}")),
        };
        if let Err(e) = spawn_feeders(Arc::downgrade(self), Arc::downgrade(&handle), &active) {
            active.store(false, Ordering::SeqCst);
            return self.fail(format!("{e:#}"));
        }
        let old = self.telegram.running.lock().replace(Running { handle, active });
        drop(old);
    }

    /// Stops the bot that runs, if any. Its threads end soon, and the handle
    /// waits for them a little. Nothing is held meanwhile.
    fn stop_bot(&self) {
        let running = self.telegram.running.lock().take();
        if let Some(running) = running {
            // First, so that the bot's callbacks stop acting while it winds down.
            running.active.store(false, Ordering::SeqCst);
            drop(running);
        }
    }

    fn release(&self) {
        let presence = self.telegram.presence.lock().take();
        drop(presence);
    }

    fn forget_memory(&self) -> Result<()> {
        let _memory = self.telegram.memory.lock();
        self.store.set_setting(MEMORY, None)
    }

    fn publish_status(&self, status: TelegramStatus) {
        let mut state = self.state();
        if state.snapshot.telegram != status {
            self.publish(&mut state, Change::Telegram(status));
        }
    }

    /// Shows why the bot does not run. The core goes on without it.
    fn fail(&self, reason: String) {
        log!("telegram: {reason}");
        self.publish_status(TelegramStatus { state: TelegramState::Failed { reason }, ..Default::default() });
    }
}

/// Two threads that give the bot the core: the state and the changes after it,
/// and the turns that end. Each ends when the bot stops or the core goes.
fn spawn_feeders(core: Weak<Core>, handle: Weak<Handle>, active: &Arc<AtomicBool>) -> std::io::Result<()> {
    let (events_core, events_handle, events_active) = (core.clone(), handle.clone(), Arc::clone(active));
    thread::Builder::new()
        .name("bc-telegram-events".into())
        .spawn(move || feed_events(&events_core, &events_handle, &events_active))?;
    let turns_active = Arc::clone(active);
    thread::Builder::new()
        .name("bc-telegram-turns".into())
        .spawn(move || feed_turns(&core, &handle, &turns_active))?;
    Ok(())
}

/// The state, then every change after it. A listener that falls behind is
/// dropped, and then the state is sent again.
fn feed_events(core: &Weak<Core>, handle: &Weak<Handle>, active: &AtomicBool) {
    while active.load(Ordering::SeqCst) {
        let Some(core_now) = core.upgrade() else { return };
        let (snapshot, events) = core_now.listen();
        drop(core_now);
        if !deliver(handle, Input::Snapshot(Box::new(snapshot))) {
            return;
        }
        loop {
            if !active.load(Ordering::SeqCst) {
                return;
            }
            match events.recv_timeout(LOOK) {
                Ok(Some(event)) => {
                    if !deliver(handle, Input::Event(Box::new(event))) {
                        return;
                    }
                }
                // The core stops.
                Ok(None) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

/// The turns that end. A listener that falls behind is listened to again.
fn feed_turns(core: &Weak<Core>, handle: &Weak<Handle>, active: &AtomicBool) {
    while active.load(Ordering::SeqCst) {
        let Some(core_now) = core.upgrade() else { return };
        let turns = core_now.turns();
        drop(core_now);
        loop {
            if !active.load(Ordering::SeqCst) {
                return;
            }
            match turns.recv_timeout(LOOK) {
                Ok(turn) => {
                    let turn = Turn { session: turn.session, prompt: turn.prompt, text: turn.text };
                    if !deliver(handle, Input::Turn(turn)) {
                        return;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}

/// False if the bot is gone.
fn deliver(handle: &Weak<Handle>, input: Input) -> bool {
    handle.upgrade().is_some_and(|handle| handle.send(input))
}

/// The shape of what BotFather gives: `<digits>:<at least 30 characters>`.
fn looks_like_token(token: &str) -> bool {
    let Some((id, secret)) = token.split_once(':') else { return false };
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && secret.len() >= 30
        && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The token, if there is a file. A file that others can read is made
/// private again first.
fn read_token(path: &Path) -> Result<Option<Secret>> {
    if !path.exists() {
        return Ok(None);
    }
    restrict(path)?;
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let token = text.trim();
    ensure!(looks_like_token(token), "the token file is damaged: send the token again");
    Ok(Some(Secret(token.to_owned())))
}

/// Writes the token to a file of its own, created with its mode, and then
/// renamed over the old one: a crash leaves the old token or the new one.
fn write_token(path: &Path, token: &str) -> Result<()> {
    let temp = path.with_extension("token.tmp");
    let _ = fs::remove_file(&temp);
    let written = (|| -> Result<()> {
        let mut file = create_private(&temp)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

fn remove_if_there(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).open(path)
}

#[cfg(unix)]
fn restrict(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        log!("telegram: the token file was readable by others, now only by its user");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn restrict(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_has_the_shape_of_botfathers() {
        let good = "123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw";
        assert!(looks_like_token(good));
        assert!(!looks_like_token("abc:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw"));
        assert!(!looks_like_token("123456789:short"));
        assert!(!looks_like_token("123456789AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw"));
        assert!(!looks_like_token("123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDs aw"));
    }
}
