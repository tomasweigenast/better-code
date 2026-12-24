//! The remote control of what is going on, through a Telegram bot: one topic
//! for each project, in the private chat of the bot with its user.
//!
//! It goes on with what runs and unblocks it. It never starts, sets up or
//! deletes anything: everything that it can ask of the core is an [`Action`].
//!
//! - `bot` decides. It has no I/O: an [`Input`] gives [`Effect`]s.
//! - `render` writes the messages, in the HTML of Telegram.
//! - `api` talks to Telegram.
//! - `runner` has the threads, and does what `bot` says.

pub mod api;
pub mod bot;
pub mod render;
mod runner;

/// The fake Telegram of the tests of this crate, shared with its integration tests.
#[cfg(test)]
#[path = "../tests/fake/mod.rs"]
mod fake;

use bc_proto::{Answer, Event, Millis, QuestionId, Secret, SessionId, Snapshot, TelegramStatus};
use serde_json::Value;

pub use runner::{Handle, start};

/// Everything that can be done from Telegram. The core checks each one again.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Writes to a Claude session that runs, and sends it.
    Say {
        session: SessionId,
        text: String,
    },
    /// Only once, never for ever. Refused if `permission` is not the one that
    /// the session shows now.
    AnswerPermission {
        session: SessionId,
        permission: u64,
        allow: bool,
    },
    AnswerQuestion {
        question: QuestionId,
        answer: Answer,
    },
    /// Stops the turn of a session that works.
    Interrupt {
        session: SessionId,
    },
}

/// What the core does for the bot.
pub trait Host: Send + Sync + 'static {
    /// The error is for the user.
    fn act(&self, action: &Action) -> Result<(), String>;
    /// Keeps the memory of the bot, which gets it back in [`Config::saved`].
    fn save(&self, saved: &Value) -> Result<(), String>;
    fn status(&self, status: TelegramStatus);
    /// Never has the token.
    fn log(&self, text: &str);
}

pub struct Config {
    pub token: Secret,
    /// `https://api.telegram.org`, or the one of a test.
    pub api: String,
    /// What [`Host::save`] got last.
    pub saved: Option<Value>,
}

/// Something that the bot is told.
#[derive(Clone, Debug)]
pub enum Input {
    /// The state of the core: at first, and whenever events were missed.
    Snapshot(Box<Snapshot>),
    Event(Box<Event>),
    /// A session ended its turn.
    Turn(Turn),
    /// A code that makes whoever sends it the user, until then. It takes the
    /// place of the one before.
    Pairing {
        code: Secret,
        until: Millis,
    },
    /// Telegram answers.
    Connected(BotInfo),
    /// It can't be reached and is being retried or, if `fatal`, it is not.
    Lost {
        reason: String,
        fatal: bool,
    },
    /// What was written to the bot. `next` is the offset after all of it.
    Incoming {
        items: Vec<Incoming>,
        next: i64,
    },
    /// How a [`Effect::Call`] went.
    Done {
        tag: u64,
        result: Result<Outcome, CallError>,
    },
    /// How a [`Effect::Act`] went.
    Acted {
        tag: u64,
        result: Result<(), String>,
    },
    /// Every second.
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub session: SessionId,
    /// What began it, if it is known.
    pub prompt: Option<String>,
    /// The whole answer, in Markdown. It can be empty.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotInfo {
    /// Without `@`.
    pub username: String,
    /// Whether it can have topics in private chats.
    pub topics: bool,
}

/// Who writes to the bot. It can be anybody.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    pub id: i64,
    pub name: String,
    pub chat: i64,
    /// Whether the chat is the private one with the bot.
    pub private: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Incoming {
    Message {
        from: Sender,
        id: i64,
        topic: Option<i64>,
        /// The message that it answers. The one that opens a topic is not one.
        reply_to: Option<i64>,
        at: Millis,
        /// `None`: something else, such as a photo.
        text: Option<String>,
    },
    Button {
        from: Sender,
        /// To answer it, which ends its spinner.
        query: String,
        message: Option<i64>,
        data: String,
    },
}

/// Something to do for the bot, in this order.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Its result comes back as [`Input::Done`].
    Call {
        tag: u64,
        chat: i64,
        call: Call,
    },
    /// Its result comes back as [`Input::Acted`].
    Act {
        tag: u64,
        action: Action,
    },
    Save(Value),
    Status(TelegramStatus),
}

/// A request to Telegram. Texts are HTML, and fit in a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// → [`Outcome::Topic`]
    CreateTopic {
        name: String,
        icon: Icon,
    },
    EditTopic {
        topic: i64,
        name: String,
        icon: Icon,
    },
    /// → [`Outcome::Message`]
    Send {
        topic: Option<i64>,
        reply_to: Option<i64>,
        html: String,
        buttons: Buttons,
        silent: bool,
    },
    /// Without buttons, the ones that it had go away.
    Edit {
        message: i64,
        html: String,
        buttons: Buttons,
    },
    Delete {
        message: i64,
    },
    Pin {
        message: i64,
    },
    /// `alert`: in a dialog, and not in passing.
    AnswerButton {
        query: String,
        text: Option<String>,
        alert: bool,
    },
}

/// What a topic shows next to its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    /// Something goes on.
    Active,
    /// Nothing does.
    Quiet,
    Inbox,
}

/// Rows of buttons.
pub type Buttons = Vec<Vec<Button>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub text: String,
    pub does: Press,
    pub look: Look,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// Comes back as [`Incoming::Button`]. At most 64 bytes.
    Data(String),
    Open(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Plain,
    /// Green.
    Good,
    /// Red.
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Message(i64),
    Topic(i64),
    Ok,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The message or the topic is not there any more: the user deleted it.
    Gone,
    /// The user blocked the bot.
    Blocked,
    /// It was tried several times, or it is not Telegram's to say: the next
    /// call may go on.
    Failed(String),
    /// The request left and its answer was lost: it may have been done or not.
    Unknown(String),
    /// Telegram refused this call for good (a 4xx that is not one of the above),
    /// so it is not sent again as it is. Only this item gives up.
    Refused(String),
}
