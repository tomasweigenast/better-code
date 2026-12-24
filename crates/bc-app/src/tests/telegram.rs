//! Settings > Telegram: each state of the page, what its buttons send, and
//! that the token does not stay in the window.

use bc_proto::{Change, TelegramState, TelegramStatus};

use crate::fakes::TelegramBot;

use super::*;

const TOKEN: &str = "123456:ABCDEFGHIJKLMNOP";

fn status(state: TelegramState, user: Option<&str>, needs_topics: bool) -> TelegramStatus {
    TelegramStatus {
        state,
        bot: Some("better_code_demo_bot".into()),
        user: user.map(str::to_owned),
        needs_topics,
    }
}

/// The page, with the status that the core has.
async fn telegram_ui(cx: &mut TestAppContext, status: TelegramStatus) -> Ui<'_> {
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.snapshot(vec![]);
    // The bot of the fake answers the same as the status that the window has.
    *ui.link.telegram.lock() = TelegramBot::with(status.clone());
    ui.link.change(Change::Telegram(status));
    ui.show_settings(Page::Telegram);
    ui
}

#[gpui_kit::test]
async fn off_asks_for_a_token_and_connects_only_with_one(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Off, None, false)).await;
    assert!(ui.sees("telegram-token"));
    assert!(ui.disabled("telegram-connect"), "nothing to send yet");
    ui.click("telegram-token");
    ui.input(TOKEN);
    assert!(!ui.disabled("telegram-connect"));
    ui.click("telegram-connect");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["action"]["action"], json!("set_token"));
    assert_eq!(asked[0]["action"]["token"], json!(TOKEN));
}

#[gpui_kit::test]
async fn the_token_is_cleared_once_the_core_accepts_it(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Off, None, false)).await;
    ui.click("telegram-token");
    ui.input(TOKEN);
    ui.click("telegram-connect");
    // The core accepted it: the field goes, and the token is not shown again.
    assert!(!ui.sees("telegram-token"));
    assert_eq!(ui.link.asked().len(), 1);
}

#[gpui_kit::test]
async fn a_token_that_the_core_refuses_is_kept_in_the_field(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Off, None, false)).await;
    ui.click("telegram-token");
    ui.input("not a token");
    *ui.link.error.lock() = Some("That is not a token of @BotFather.".into());
    ui.click("telegram-connect");
    assert_eq!(ui.link.asked().len(), 1);
    assert!(!ui.disabled("telegram-connect"), "what was typed is kept for another try");
}

#[gpui_kit::test]
async fn connecting_has_no_field_and_failed_asks_again(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Connecting, None, false)).await;
    assert!(!ui.sees("telegram-token"));
    ui.link.change(Change::Telegram(status(
        TelegramState::Failed { reason: "Telegram says the token was revoked.".into() },
        None,
        false,
    )));
    ui.settle();
    assert!(ui.sees("telegram-token"), "a new token goes on from here");
}

#[gpui_kit::test]
async fn needs_topics_is_said_until_the_bot_is_ready(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Unpaired, None, true)).await;
    assert!(ui.sees("telegram-topics"));
    ui.link.change(Change::Telegram(status(TelegramState::Unpaired, None, false)));
    ui.settle();
    assert!(!ui.sees("telegram-topics"));
}

#[gpui_kit::test]
async fn unpaired_asks_for_a_code_that_is_shown_until_the_account_is_linked(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Unpaired, None, false)).await;
    assert!(!ui.sees("telegram-pairing"), "no code before asking");
    ui.click("telegram-pair");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["action"]["action"], json!("pair"));
    assert!(ui.sees("telegram-pairing"));
    assert!(ui.sees("telegram-copy"));
    assert!(ui.sees("telegram-open"));

    ui.link.change(Change::Telegram(status(TelegramState::Ready, Some("demo_user"), false)));
    ui.settle();
    assert!(!ui.sees("telegram-pairing"), "the code is gone once it has done its work");
    assert!(ui.sees("telegram-link-another"));
    assert!(ui.sees("telegram-disconnect"));
}

#[gpui_kit::test]
async fn linking_another_account_shows_a_code_and_drops_it_when_the_account_changes(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Ready, Some("first"), false)).await;
    ui.click("telegram-link-another");
    assert_eq!(ui.link.asked()[0]["action"]["action"], json!("pair"));
    assert!(ui.sees("telegram-pairing"));
    // Still the same account: the code is still waiting.
    ui.link.change(Change::Telegram(status(TelegramState::Ready, Some("first"), false)));
    ui.settle();
    assert!(ui.sees("telegram-pairing"));
    ui.link.change(Change::Telegram(status(TelegramState::Ready, Some("second"), false)));
    ui.settle();
    assert!(!ui.sees("telegram-pairing"));
}

#[gpui_kit::test]
async fn ready_has_no_token_field_and_no_new_code_until_asked(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Ready, Some("demo_user"), false)).await;
    assert!(ui.sees("telegram-link-another"));
    assert!(!ui.sees("telegram-token"));
    assert!(!ui.sees("telegram-pair"));
}

#[gpui_kit::test]
async fn disconnect_asks_first_and_then_forgets(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Ready, Some("demo_user"), false)).await;
    ui.click("telegram-disconnect");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    assert!(ui.link.asked().is_empty(), "nothing is forgotten before the user agrees");
    ui.click("ok");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["action"]["action"], json!("remove"));
}

#[gpui_kit::test]
async fn a_code_goes_when_the_remote_control_is_removed(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Unpaired, None, false)).await;
    ui.click("telegram-pair");
    assert!(ui.sees("telegram-pairing"));
    ui.link.change(Change::Telegram(TelegramStatus::default()));
    ui.settle();
    assert!(!ui.sees("telegram-pairing"));
}

#[gpui_kit::test]
async fn a_bot_can_be_taken_away_in_every_state_but_off(cx: &mut TestAppContext) {
    let mut ui = telegram_ui(cx, status(TelegramState::Off, None, false)).await;
    assert!(!ui.sees("telegram-disconnect"));
    let failed = TelegramState::Failed { reason: "no".into() };
    for state in [TelegramState::Connecting, TelegramState::Unpaired, failed, TelegramState::Ready] {
        ui.link.change(Change::Telegram(status(state.clone(), None, true)));
        ui.settle();
        assert!(ui.sees("telegram-disconnect"), "{state:?}");
    }
}
