//! Settings > Prompts and Settings > Backends: what the user changes, and what
//! the core refuses.

use gpui_kit::TestAppContext;

use super::*;
use crate::fakes::ConfigStore;

async fn settings_ui(cx: &mut TestAppContext) -> Ui<'_> {
    let link = Arc::new(Fake::default());
    *link.config.lock() = ConfigStore::sample();
    Ui::new(cx, link).await
}

#[gpui_kit::test]
async fn a_prompt_shows_its_default_beside_what_the_user_wrote(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-memory.extract");
    assert!(ui.sees("prompt-default-memory.extract"), "the default is beside the text");
    assert!(ui.sees("prompt-yours-memory.extract"), "what the user wrote is beside it");
    assert!(ui.disabled("prompt-save"), "nothing to save before the user writes");
}

#[gpui_kit::test]
async fn a_prompt_text_that_is_not_saved_is_kept_when_the_user_moves_about(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-memory.extract");
    ui.click("prompt-yours-memory.extract");
    ui.input(" Be short.");
    assert!(!ui.disabled("prompt-save"), "the change can be saved");
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-memory.extract");
    assert!(!ui.disabled("prompt-save"), "the change is still there after moving about");
    assert!(ui.link.asked().is_empty(), "moving about saves nothing");
}

#[gpui_kit::test]
async fn saving_a_prompt_sends_the_text_and_the_default_comes_back_with_restore(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-yours-hooks.deny_ask");
    ui.input(" Use bcode ask.");
    ui.click("prompt-save");
    ui.settle();
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["op"], json!("set_prompt"));
    assert_eq!(asked[0]["key"], json!("hooks.deny_ask"));
    assert!(asked[0]["text"].as_str().is_some_and(|t| t.ends_with("Use bcode ask.")), "{asked:?}");
}

#[gpui_kit::test]
async fn a_text_that_the_core_refuses_shows_why_and_keeps_what_was_written(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-memory.pick");
    ui.click("prompt-yours-memory.pick");
    ui.input(" Mention {{ secret }}.");
    ui.click("prompt-save");
    ui.settle();
    assert!(ui.sees("prompt-error"), "the reason of the refusal is shown");
    assert!(!ui.disabled("prompt-save"), "what was written is still there to fix");
}

#[gpui_kit::test]
async fn restore_sends_no_text_so_the_default_is_used_again(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-yours-hooks.deny_ask");
    ui.input(" Changed.");
    ui.click("prompt-save");
    ui.settle();
    ui.click("prompt-restore");
    ui.settle();
    let asked = ui.link.asked();
    assert_eq!(asked.last().map(|r| r["text"].clone()), Some(Value::Null), "{asked:?}");
}

#[gpui_kit::test]
async fn the_built_in_backends_have_no_remove_and_the_others_can_be_edited(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    assert!(!ui.sees("backend-remove-claude"), "a built-in backend stays");
    assert!(ui.sees("backend-remove-local"), "a backend that was set up can be removed");
    assert!(ui.sees("backend-edit-local"), "and edited");
}

#[gpui_kit::test]
async fn a_backend_from_scratch_is_sent_with_its_usual_fields(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    ui.click("backend-add-empty");
    ui.click("backend-name");
    ui.input("aider");
    ui.click("backend-command");
    ui.input("aider");
    ui.click("backend-save");
    ui.settle();
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["op"], json!("set_backend"));
    assert_eq!(asked[0]["name"], json!("aider"));
    assert_eq!(asked[0]["spec"]["command"], json!("aider"));
}

#[gpui_kit::test]
async fn a_json_that_is_not_valid_says_so_and_nothing_is_sent(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    ui.click("backend-add-empty");
    ui.click("backend-name");
    ui.input("broken");
    ui.click("backend-json");
    ui.input(" { nope");
    ui.click("backend-save");
    ui.settle();
    assert!(ui.sees("backend-form-error"), "the reason is shown");
    assert!(ui.link.asked().is_empty(), "nothing is sent");
}

#[gpui_kit::test]
async fn a_removal_that_the_core_refuses_says_why_in_its_row(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    ui.click("backend-remove-local");
    ui.settle();
    assert!(ui.sees("backend-error-local"), "the reason of the refusal is in its row");
}

#[gpui_kit::test]
async fn saving_a_backend_keeps_its_env_values_that_are_hidden(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    ui.click("backend-edit-local");
    ui.click("backend-save");
    ui.settle();
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["spec"]["env"]["values"]["TOKEN"], json!("secret"), "{asked:?}");
}

#[gpui_kit::test]
async fn a_preset_opens_the_form_with_its_arguments(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Backends);
    ui.click("backend-preset-aider");
    ui.click("backend-name");
    ui.input("mine");
    ui.click("backend-save");
    ui.settle();
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["spec"]["args"], json!(["--message", "{prompt}"]), "{asked:?}");
}

#[gpui_kit::test]
async fn keeping_the_mac_awake_is_a_switch_in_general(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::General);
    ui.click("keep-awake");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["changes"], json!({ "keep_awake": true }));
}
