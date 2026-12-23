//! Settings > Backends: the programs that run the agents. The built-in ones
//! stay; the others are set up here, from a preset or from scratch.

use std::collections::HashMap;

use bc_proto::{BackendInfo, Preset, Reply, Request};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Map, Value, json};

use crate::core::Core;

/// What the env values look like when they are not shown.
const MASK: &str = "••••••";

/// The backend that is being set up: its usual fields, and the rest as JSON.
struct Editing {
    /// The name when it was set up before; `None` for a new one.
    existing: Option<String>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    model: Entity<InputState>,
    timeout: Entity<InputState>,
    json: Entity<TextareaState>,
    /// The spec as the core has it, to keep the env values that are masked.
    original: Option<Value>,
    error: Option<String>,
}

/// The backends, the presets, and the one that is being edited.
pub struct BackendsForm {
    backends: Vec<BackendInfo>,
    presets: Vec<Preset>,
    editing: Option<Editing>,
    /// Why the core refused a removal, per backend.
    errors: HashMap<String, String>,
}

impl BackendsForm {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut form = Self { backends: vec![], presets: vec![], editing: None, errors: HashMap::new() };
        form.reload(cx);
        form
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        // The other pages offer them too.
        Core::global(cx).update(cx, |core, cx| core.load_backends(cx));
        let backends = Core::request(Request::Backends, cx);
        let presets = Core::request(Request::Presets, cx);
        cx.spawn(async move |this, cx| {
            let backends = backends.await;
            let presets = presets.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Reply::Backends(backends)) = backends {
                    this.backends = backends;
                }
                if let Ok(Reply::Presets(presets)) = presets {
                    this.presets = presets;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the form for a new backend, from a preset or empty.
    fn add(&mut self, preset: Option<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let spec = preset.map(|spec| mask_env(&spec)).unwrap_or_else(|| json!({}));
        self.open(None, spec, None, window, cx);
    }

    /// Opens the form for a backend that was set up before.
    fn edit(&mut self, backend: &BackendInfo, window: &mut Window, cx: &mut Context<Self>) {
        let Some(spec) = backend.spec.clone() else { return };
        self.errors.remove(&backend.name);
        self.open(Some(backend.name.clone()), mask_env(&spec), Some(spec), window, cx);
    }

    fn open(
        &mut self,
        existing: Option<String>,
        spec: Value,
        original: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field =
            |value: String, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                state.update(cx, |input, cx| input.set_value(value, window, cx));
                state
            };
        let text = |key: &str| spec.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let name = field(existing.clone().unwrap_or_default(), "e.g. aider", window, cx);
        let command = field(text("command"), "The program, e.g. claude", window, cx);
        let model = field(text("model"), "Optional", window, cx);
        let timeout = field(text("timeout"), "e.g. 1h30m", window, cx);
        let rest = serde_json::to_string_pretty(&spec).unwrap_or_default();
        let json = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 10));
        json.update(cx, |text, cx| text.set_value(rest, window, cx));
        self.editing = Some(Editing { existing, name, command, model, timeout, json, original, error: None });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        cx.notify();
    }

    /// Sends the form: the usual fields are written over the JSON.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_mut() else { return };
        let name = editing.name.read(cx).value().trim().to_owned();
        let parsed = match parse_json(&editing.json.read(cx).value()) {
            Ok(value) => value,
            Err(error) => {
                editing.error = Some(error);
                cx.notify();
                return;
            }
        };
        let Value::Object(mut spec) = parsed else {
            editing.error = Some("The JSON must be an object, between { and }.".into());
            cx.notify();
            return;
        };
        let usual = [
            ("command", editing.command.read(cx).value().trim().to_owned()),
            ("model", editing.model.read(cx).value().trim().to_owned()),
            ("timeout", editing.timeout.read(cx).value().trim().to_owned()),
        ];
        for (key, value) in usual {
            if value.is_empty() {
                spec.remove(key);
            } else {
                spec.insert(key.to_owned(), Value::String(value));
            }
        }
        if name.is_empty() {
            editing.error = Some("The name is empty.".into());
            cx.notify();
            return;
        }
        // The values that are masked are the ones the core has.
        restore_env(&mut spec, editing.original.as_ref());
        let spec = Value::Object(spec);
        let task = Core::request(Request::SetBackend { name: name.clone(), spec: Some(spec) }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.editing = None;
                        this.reload(cx);
                    }
                    Err(error) => {
                        if let Some(editing) = this.editing.as_mut() {
                            editing.error = Some(format!("{error:#}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove(&mut self, name: String, cx: &mut Context<Self>) {
        self.errors.remove(&name);
        let task = Core::request(Request::SetBackend { name: name.clone(), spec: None }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => this.reload(cx),
                    Err(error) => {
                        this.errors.insert(name, format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        v_flex().gap_2().children(self.backends.iter().map(|backend| {
            let models = if backend.models.is_empty() {
                "No models listed".to_owned()
            } else {
                backend.models.join(", ")
            };
            let name = backend.name.clone();
            let remove_name = backend.name.clone();
            let edit_backend = backend.clone();
            let actions = match backend.spec {
                None => div().text_xs().text_color(muted).child("Built in").into_any_element(),
                Some(_) => h_flex()
                    .gap_2()
                    .child(
                        Button::new(SharedString::from(format!("backend-edit-{name}")))
                            .ghost()
                            .small()
                            .label("Edit")
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.edit(&edit_backend, window, cx)),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("backend-remove-{name}")))
                            .ghost()
                            .small()
                            .label("Remove")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.remove(remove_name.clone(), cx)),
                            ),
                    )
                    .into_any_element(),
            };
            let error = self.errors.get(&backend.name).cloned();
            v_flex()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(backend.name.clone()),
                                )
                                .child(div().text_xs().text_color(muted).child(models)),
                        )
                        .child(actions),
                )
                .children(error.map(|error| {
                    div()
                        .id(SharedString::from(format!("backend-error-{}", backend.name)))
                        .test_support()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error)
                }))
        }))
    }

    fn render_presets(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let mut buttons = vec![
            Button::new("backend-add-empty")
                .small()
                .outline()
                .label("Empty")
                .on_click(cx.listener(|this, _, window, cx| this.add(None, window, cx)))
                .into_any_element(),
        ];
        buttons.extend(self.presets.iter().map(|preset| {
            let spec = preset.spec.clone();
            let name = preset.name.clone();
            Button::new(SharedString::from(format!("backend-preset-{name}")))
                .small()
                .outline()
                .label(name)
                .on_click(cx.listener(move |this, _, window, cx| this.add(Some(spec.clone()), window, cx)))
                .into_any_element()
        }));
        v_flex()
            .gap_2()
            .child(div().text_xs().text_color(muted).child("Add one from a preset, or from scratch"))
            .child(h_flex().gap_2().flex_wrap().children(buttons))
    }

    fn render_editing(&self, editing: &Editing, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let env = env_names(editing.original.as_ref());
        let title = match &editing.existing {
            Some(name) => format!("Edit {name}"),
            None => "New backend".to_owned(),
        };
        let name_field = match editing.existing {
            Some(_) => div().text_sm().child(editing.name.read(cx).value().to_string()).into_any_element(),
            None => Input::new(&editing.name).id("backend-name").aria_label("Name").into_any_element(),
        };
        v_flex()
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("backend-save")
                                    .small()
                                    .primary()
                                    .label("Save")
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            )
                            .child(
                                Button::new("backend-cancel")
                                    .small()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    ),
            )
            .children(editing.error.clone().map(|error| {
                div()
                    .id("backend-form-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error)
            }))
            .child(field("Name", name_field, muted))
            .child(field(
                "Command",
                Input::new(&editing.command).id("backend-command").aria_label("Command").into_any_element(),
                muted,
            ))
            .child(field(
                "Model",
                Input::new(&editing.model).id("backend-model").aria_label("Model").into_any_element(),
                muted,
            ))
            .child(field(
                "Timeout",
                Input::new(&editing.timeout).id("backend-timeout").aria_label("Timeout").into_any_element(),
                muted,
            ))
            .children((!env.is_empty()).then(|| {
                div().text_xs().text_color(muted).child(format!(
                    "Environment: {} (the values are hidden; they stay as they are)",
                    env.join(", ")
                ))
            }))
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("Everything else, as JSON"))
                    .child(
                        div()
                            .id("backend-json")
                            .test_support()
                            .child(Textarea::new(&editing.json).aria_label("Everything else, as JSON")),
                    ),
            )
    }
}

fn field(label: &'static str, input: AnyElement, muted: Hsla) -> impl IntoElement {
    v_flex().gap_1().child(div().text_xs().text_color(muted).child(label)).child(input)
}

/// The spec with its env values masked, as the form shows it.
fn mask_env(spec: &Value) -> Value {
    let mut spec = spec.clone();
    if let Some(values) = spec.pointer_mut("/env/values").and_then(Value::as_object_mut) {
        for value in values.values_mut() {
            *value = Value::String(MASK.into());
        }
    }
    spec
}

/// Puts the values of the core back where the form had them masked.
fn restore_env(spec: &mut Map<String, Value>, original: Option<&Value>) {
    let Some(values) =
        spec.get_mut("env").and_then(|env| env.get_mut("values")).and_then(Value::as_object_mut)
    else {
        return;
    };
    let before = original.and_then(|o| o.pointer("/env/values")).and_then(Value::as_object);
    for (key, value) in values.iter_mut() {
        if let (Some(MASK), Some(kept)) = (value.as_str(), before.and_then(|b| b.get(key))) {
            *value = kept.clone();
        }
    }
    values.retain(|_, value| value.as_str() != Some(MASK));
}

/// The names of the env variables, never their values.
fn env_names(spec: Option<&Value>) -> Vec<String> {
    spec.and_then(|s| s.pointer("/env/values"))
        .and_then(Value::as_object)
        .map(|v| v.keys().cloned().collect())
        .unwrap_or_default()
}

fn parse_json(text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text).map_err(|e| format!("The JSON is not valid: {e}"))
}

impl Render for BackendsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing =
            self.editing.as_ref().map(|editing| self.render_editing(editing, cx).into_any_element());
        v_flex()
            .gap_4()
            .child(self.render_list(cx))
            .when_some(editing, |col, editing| col.child(editing))
            .when(self.editing.is_none(), |col| col.child(self.render_presets(cx)))
            .into_any_element()
    }
}
