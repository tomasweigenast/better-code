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
async fn a_prompt_says_that_it_is_modified_only_when_it_is(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-hooks.deny_ask");
    assert!(ui.disabled("prompt-save"), "nothing to save before the user writes");
    assert!(!ui.sees("prompt-modified"), "it is the default");
    assert!(!ui.sees("prompt-restore"), "there is nothing to restore");
    ui.click("prompt-text-hooks.deny_ask");
    ui.input(" Changed.");
    assert!(ui.sees("prompt-modified") && ui.sees("prompt-restore"), "modified before it is saved");
    ui.click("prompt-save");
    assert!(ui.disabled("prompt-save"), "it is saved");
    assert!(ui.sees("prompt-modified") && ui.sees("prompt-restore"), "and still modified");
}

/// Where an element is, from the top of the window.
fn place(ui: &mut Ui, id: &'static str) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    ui.act(|window, _| window.find(element(window, id)).bounds())
}

#[gpui_kit::test]
async fn the_editor_stays_in_sight_while_the_list_scrolls(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    let mut store = ConfigStore::sample();
    let sample = store.prompts[0].clone();
    store.prompts[0].default = "A line.\n".repeat(300);
    store
        .prompts
        .extend((0..80).map(|n| bc_proto::PromptInfo { key: format!("more.p{n}"), ..sample.clone() }));
    *link.config.lock() = store;
    let mut ui = Ui::new(cx, link).await;
    ui.show_settings(Page::Prompts);
    let (text, save) = (place(&mut ui, "prompt-text-memory.extract"), place(&mut ui, "prompt-save"));
    assert!(text.size.height > px(200.), "the editor takes the height there is: {text:?}");
    assert!(save.bottom() <= px(800.), "the buttons are in sight: {save:?}");
    let first = place(&mut ui, "prompt-memory.extract");
    let down = gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-300.)));
    ui.act(|window, cx| window.scroll("prompt-list", down, cx));
    assert!(place(&mut ui, "prompt-memory.extract").top() < first.top(), "the list scrolls");
    assert_eq!(place(&mut ui, "prompt-text-memory.extract"), text, "the editor does not move");
    ui.act(|window, cx| window.scroll("prompt-text-memory.extract", down, cx));
    assert_eq!(place(&mut ui, "prompt-save"), save, "the page does not scroll with the text");
}

#[gpui_kit::test]
async fn a_prompt_text_that_is_not_saved_is_kept_when_the_user_moves_about(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-memory.extract");
    ui.click("prompt-text-memory.extract");
    ui.input(" Be short.");
    assert!(!ui.disabled("prompt-save"), "the change can be saved");
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-memory.extract");
    assert!(!ui.disabled("prompt-save"), "the change is still there after moving about");
    assert!(ui.link.asked().is_empty(), "moving about saves nothing");
}

#[gpui_kit::test]
async fn saving_a_prompt_sends_the_text(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-text-hooks.deny_ask");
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
    ui.click("prompt-text-memory.pick");
    ui.input(" Mention {{ secret }}.");
    ui.click("prompt-save");
    ui.settle();
    assert!(ui.sees("prompt-error"), "the reason of the refusal is shown");
    assert!(!ui.disabled("prompt-save"), "what was written is still there to fix");
}

#[gpui_kit::test]
async fn restore_asks_and_then_the_default_is_used_again(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::Prompts);
    ui.click("prompt-hooks.deny_ask");
    ui.click("prompt-text-hooks.deny_ask");
    ui.input(" Changed.");
    ui.click("prompt-save");
    ui.settle();
    ui.link.asked();
    ui.click("prompt-restore");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)), "it asks first");
    ui.click("cancel");
    assert!(ui.link.asked().is_empty(), "cancelled: nothing changes");
    assert!(ui.sees("prompt-modified"), "and the text stays");
    ui.click("prompt-restore");
    ui.click("ok");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["text"], Value::Null, "{asked:?}");
    assert!(!ui.sees("prompt-modified") && !ui.sees("prompt-restore"), "it is the default again");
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

#[gpui_kit::test]
async fn the_sound_is_a_switch_in_general(cx: &mut TestAppContext) {
    let mut ui = settings_ui(cx).await;
    ui.show_settings(Page::General);
    ui.click("sound");
    let asked = ui.link.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["changes"], json!({ "sound": false }));
}
