//! The remote control through Telegram: how it is set up, and how it is.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Millis;

/// A text that is never written in a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// How the bot is. It has nothing secret: every client gets it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramStatus {
    pub state: TelegramState,
    /// The name of the bot, without `@`, once Telegram said it.
    pub bot: Option<String>,
    /// The name of the only user that it obeys.
    pub user: Option<String>,
    /// The user has to turn on the topics of the bot in BotFather: without them
    /// nothing is sent.
    pub needs_topics: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelegramState {
    /// It has no token.
    #[default]
    Off,
    /// Also when the network is lost: it is being retried.
    Connecting,
    /// It works, and waits for the message of its user with the code.
    Unpaired,
    Ready,
    /// It does not go on until the user does something, such as another token.
    Failed {
        reason: String,
    },
}

/// Only for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum TelegramAction {
    /// The token of a bot, from BotFather. Forgets the one there was, and its
    /// user. → [`crate::Reply::Ok`]
    SetToken { token: Secret },
    /// A new code; the one before is no longer good. Whoever sends it to the
    /// bot takes the place of its user. → [`crate::Reply::TelegramPairing`]
    Pair,
    /// Forgets the token, the user and the topics. What is in Telegram stays.
    /// → [`crate::Reply::Ok`]
    Remove,
}

/// How to become the user of the bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramPairing {
    pub code: Secret,
    /// Opens the chat with the bot and sends the code.
    pub link: Secret,
    /// When the code stops working.
    pub until: Millis,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_not_in_what_is_logged() {
        let action = TelegramAction::SetToken { token: Secret("123:abc".into()) };
        assert!(!format!("{action:?}").contains("abc"));
        assert_eq!(serde_json::to_value(&action).unwrap()["token"], "123:abc");
    }
}
