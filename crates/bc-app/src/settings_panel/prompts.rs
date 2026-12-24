//! Settings > Prompts: what the agents are told. One editor, always in sight,
//! has the text that is used; the one that is not saved yet is kept until it is.

use std::collections::HashMap;

use bc_proto::{PromptInfo, Reply, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::config::origin;
use crate::core::Core;

/// The prompts of the core, and the text of each editor.
pub struct PromptsForm {
    prompts: Vec<PromptInfo>,
    selected: Option<String>,
    editors: HashMap<String, Entity<TextareaState>>,
    /// The saved text that each editor was last given. An editor whose text
    /// is still that one takes what the core saves next.
    synced: HashMap<String, String>,
    /// Why the core refused the last change of a prompt.
    errors: HashMap<String, String>,
}

impl PromptsForm {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut form = Self {
            prompts: vec![],
            selected: None,
            editors: HashMap::new(),
            synced: HashMap::new(),
            errors: HashMap::new(),
        };
        form.reload(cx);
        form
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let task = Core::request(Request::Prompts, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(Reply::Prompts(prompts)) = task.await {
                let _ = this.update(cx, |this, cx| {
                    this.prompts = prompts;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The prompt that is open: the one chosen, else the first.
    fn current(&self) -> Option<&PromptInfo> {
        let chosen = self.selected.as_ref().and_then(|key| self.prompts.iter().find(|p| &p.key == key));
        chosen.or(self.prompts.first())
    }

    /// The editor of a prompt. Its text is the saved one, unless the user has
    /// written something that is not saved yet.
    fn editor(
        &mut self,
        prompt: &PromptInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let saved = saved_text(prompt);
        let key = prompt.key.clone();
        match self.editors.get(&key).cloned() {
            None => {
                let editor = cx.new(|cx| TextareaState::new(window, cx));
                editor.update(cx, |text, cx| text.set_value(saved.clone(), window, cx));
                self.editors.insert(key.clone(), editor.clone());
                self.synced.insert(key, saved);
                editor
            }
            Some(editor) => {
                let previous = self.synced.get(&key).cloned();
                if previous.as_deref() != Some(saved.as_str()) {
                    let current = editor.read(cx).value().to_string();
                    // Only what the user did not write is replaced.
                    if previous.as_deref() == Some(current.as_str()) {
                        editor.update(cx, |text, cx| text.set_value(saved.clone(), window, cx));
                    }
                    self.synced.insert(key, saved);
                }
                editor
            }
        }
    }

    /// Saves the text of the editor, or the default when `text` is `None`.
    fn send(&mut self, key: String, text: Option<String>, cx: &mut Context<Self>) {
        self.errors.remove(&key);
        let task = Core::request(Request::SetPrompt { origin: origin(), key: key.clone(), text }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => this.reload(cx),
                    Err(error) => {
                        this.errors.insert(key, format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, key: String, cx: &mut Context<Self>) {
        let text = self.editors.get(&key).map(|editor| editor.read(cx).value().to_string());
        self.send(key, text, cx);
    }

    fn restore(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let default = self.prompts.iter().find(|p| p.key == key).map(|p| p.default.clone());
        if let (Some(editor), Some(default)) = (self.editors.get(&key).cloned(), default) {
            editor.update(cx, |text, cx| text.set_value(default, window, cx));
        }
        self.send(key, None, cx);
    }

    /// Asks before what the user wrote is lost.
    fn confirm_restore(&self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let form = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (form, restored) = (form.clone(), key.clone());
            alert
                .confirm()
                .title(format!("Restore the default of “{key}”?"))
                .description("Your text is lost.")
                .ok_text("Restore")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let _ = form.update(cx, |form, cx| form.restore(restored.clone(), window, cx));
                    true
                })
        });
    }

    fn choose(&mut self, key: String, cx: &mut Context<Self>) {
        self.selected = Some(key);
        cx.notify();
    }

    fn render_list(&self, open: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let rows = self.prompts.iter().map(|prompt| {
            let key = prompt.key.clone();
            let saved = saved_text(prompt);
            let text =
                self.editors.get(&key).map_or_else(|| saved.clone(), |e| e.read(cx).value().to_string());
            h_flex()
                .id(SharedString::from(format!("prompt-{key}")))
                .test_support()
                .flex_shrink_0()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(cx.theme().radius)
                .text_sm()
                .cursor_pointer()
                .when(open == key, |row| row.bg(cx.theme().list_active))
                .hover(|row| row.bg(cx.theme().list_hover))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(div().min_w_0().truncate().child(key.clone()))
                        .when(text != saved, |name| name.child("•")),
                )
                .when(modified(prompt, &text), |row| {
                    row.child(Icon::new(IconName::Pencil).xsmall().text_color(muted))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.choose(key.clone(), cx)))
        });
        // The space at the right is for the scrollbar.
        let rows = v_flex().size_full().gap_1().pr_3().children(rows);
        div()
            .id("prompt-list")
            .test_support()
            .w_1_3()
            .min_w_24()
            .max_w_56()
            .h_full()
            .flex_shrink_0()
            .child(rows.overflow_y_scrollbar())
    }

    fn render_editor(
        &mut self,
        prompt: &PromptInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let editor = self.editor(prompt, window, cx);
        let text = editor.read(cx).value().to_string();
        let dirty = text != saved_text(prompt);
        let modified = modified(prompt, &text);
        let key = prompt.key.clone();
        let variables =
            prompt.variables.iter().map(|name| format!("{{{{ {name} }}}}")).collect::<Vec<_>>().join("  ");
        let error = self.errors.get(&key).cloned();
        let (save_key, restore_key) = (key.clone(), key.clone());
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_3()
            .child(h_flex().gap_2().child(div().font_semibold().child(key.clone())).when(modified, |row| {
                let tag = Tag::secondary().small().child("Modified");
                row.child(div().id("prompt-modified").test_support().child(tag))
            }))
            .child(div().text_sm().text_color(muted).child(prompt.description.clone()))
            .when(!variables.is_empty(), |col| {
                col.child(div().text_xs().text_color(muted).child(format!("You can use {variables}")))
            })
            .child(
                div()
                    .id(SharedString::from(format!("prompt-text-{key}")))
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(Textarea::new(&editor).h(relative(1.)).aria_label("Text of the prompt")),
            )
            .children(prompt.problem.clone().map(|problem| {
                div().text_sm().text_color(cx.theme().warning).child(format!(
                    "better-code does not use your text: {problem}. The default is used until it is fixed."
                ))
            }))
            .children(error.map(|error| {
                div().id("prompt-error").test_support().text_sm().text_color(cx.theme().danger).child(error)
            }))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("prompt-save")
                            .small()
                            .primary()
                            .label("Save")
                            .disabled(!dirty)
                            .on_click(cx.listener(move |this, _, _, cx| this.save(save_key.clone(), cx))),
                    )
                    .when(modified, |row| {
                        row.child(
                            Button::new("prompt-restore")
                                .small()
                                .outline()
                                .label("Restore default…")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.confirm_restore(restore_key.clone(), window, cx)
                                })),
                        )
                    })
                    .when(dirty, |row| row.child(div().text_xs().text_color(muted).child("Not saved yet"))),
            )
    }
}

/// What the core uses for the prompt: the text the user wrote, else the default.
fn saved_text(prompt: &PromptInfo) -> String {
    prompt.text.clone().unwrap_or_else(|| prompt.default.clone())
}

/// Whether the text of a prompt, saved or not, is one of the user.
fn modified(prompt: &PromptInfo, text: &str) -> bool {
    prompt.text.is_some() || text != prompt.default
}

impl Render for PromptsForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(prompt) = self.current().cloned() else {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Loading the prompts…")
                .into_any_element();
        };
        let open = prompt.key.clone();
        h_flex()
            .size_full()
            .items_start()
            .gap_4()
            .child(self.render_list(&open, cx))
            .child(self.render_editor(&prompt, window, cx))
            .into_any_element()
    }
}
