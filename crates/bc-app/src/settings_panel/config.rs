//! The settings that are the app's own: general, memory, and the file that
//! holds all of the configuration.

use std::path::PathBuf;

use bc_proto::{BackendInfo, Origin, Reply, Request, Settings};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Selectable, Sizable, WindowExt};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

use super::row;
use crate::core::{Core, show_error};
use crate::dialogs;
use crate::editor;

/// Where the settings of the app are: none is a project, so it is home.
pub fn origin() -> Origin {
    Origin { directory: home(), ..Origin::default() }
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// Changes what the core has as its settings. It takes all of the changes or
/// none; a refusal is shown, and the settings stay what the core has.
pub fn change(changes: Value, window: &mut Window, cx: &mut App) {
    Core::perform(Request::ChangeSettings { origin: origin(), changes }, window, cx, |_, _, _| {});
}

/// One of a few amounts, as buttons; the one in use is pressed.
fn choose<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    change_to: impl Fn(T) -> Value + Clone + 'static,
) -> ButtonGroup {
    let buttons = options.iter().map(|&(value, label)| {
        let change_to = change_to.clone();
        Button::new(SharedString::from(format!("{id}-{label}")))
            .label(label)
            .selected(value == current)
            .on_click(move |_, window, cx| change(change_to(value), window, cx))
    });
    ButtonGroup::new(id).outline().small().children(buttons)
}

fn switch(id: &'static str, title: &'static str, on: bool, change_to: fn(bool) -> Value) -> SettingItem {
    row(title, move |_, _| {
        Switch::new(id)
            .checked(on)
            .accessibility_label(title)
            .on_change(move |on, window, cx| change(change_to(*on), window, cx))
    })
}

/// How long something is kept, where 0 is for ever.
const KEEP: [(u32, &str); 4] = [(7, "7 days"), (30, "30 days"), (90, "90 days"), (0, "Forever")];

/// The general groups after the appearance: how the agents are watched,
/// telemetry and what is kept.
pub fn general(settings: &Settings) -> Vec<SettingGroup> {
    let idle = settings.agent_idle_minutes;
    let telemetry = switch("telemetry", "Track costs", settings.telemetry, |on| json!({ "telemetry": on }))
        .description(
            "Claude sessions report what they use, so the costs here are known. \
             If you have your own OpenTelemetry, it stays.",
        );
    let (logs, transcripts) = (settings.retention.log_days, settings.retention.transcript_days);
    vec![
        SettingGroup::new().title("Agents").item(
            row("Silent for", move |_, _| {
                choose(
                    "idle",
                    &[(0, "Never"), (5, "5 min"), (10, "10 min"), (30, "30 min")],
                    idle,
                    |minutes| json!({ "agent_idle_minutes": minutes }),
                )
            })
            .description("An agent that says nothing this long is shown as stalled."),
        ),
        SettingGroup::new().title("Notifications").item(
            switch("sound", "Play a sound", settings.sound, |on| json!({ "sound": on })).description(
                "A short sound each time something new waits for you, also when it is in front of you.",
            ),
        ),
        SettingGroup::new().title("Review").item(
            switch(
                "review-window",
                "Review in a window",
                settings.review_window,
                |on| json!({ "review_window": on }),
            )
            .description("Review opens in a window of its own, maximized, instead of a tab."),
        ),
        SettingGroup::new().title("Computer").item(
            switch("keep-awake", "Keep the Mac awake", settings.keep_awake, |on| json!({ "keep_awake": on }))
                .description(
                    "While sessions, agents or plans run and the Mac is plugged in, it does not go to sleep \
                     by itself. Closing the lid still puts it to sleep.",
                ),
        ),
        SettingGroup::new().title("Editor").item(editor_row(&settings.editor)),
        SettingGroup::new().title("Telemetry").item(telemetry),
        SettingGroup::new().title("Updates").item(
            switch(
                "check-updates",
                "Check for updates",
                settings.check_updates,
                |on| json!({ "check_updates": on }),
            )
            .description(
                "Once a day, asks GitHub whether a newer release of better-code is out, and shows a note \
                 with a link. Nothing is downloaded or installed, and nothing about you is sent: the \
                 request has no account, no cookies and no data.",
            ),
        ),
        SettingGroup::new().title("Keep").items([
            row("Activity log", move |_, _| {
                choose("keep-log", &KEEP, logs, |days| json!({ "retention": { "log_days": days } }))
            })
            .description("What happened in the projects, for the inbox and the history."),
            row("Finished agents", move |_, _| {
                choose(
                    "keep-transcripts",
                    &KEEP,
                    transcripts,
                    |days| json!({ "retention": { "transcript_days": days } }),
                )
            })
            .description("The transcripts of agents that ended. Those of a plan that goes on stay."),
        ]),
        SettingGroup::new().title("Files").item(
            row("Configuration", |_, _| {
                ButtonGroup::new("config-files").outline().small().children([
                    Button::new("config-export")
                        .icon(IconName::Copy)
                        .label("Export…")
                        .on_click(|_, window, cx| export(window, cx)),
                    Button::new("config-import")
                        .icon(IconName::Folder)
                        .label("Import…")
                        .on_click(|_, window, cx| import(window, cx)),
                ])
            })
            .description("Settings, backends, prompts and the workflows, as one YAML file."),
        ),
    ]
}

/// The editor of "Open in editor": Automatic, the known editors that are
/// installed, or a command of the user's.
fn editor_row(current: &str) -> SettingItem {
    let current = current.trim().to_owned();
    let installed = editor::installed_known(&editor::System);
    let custom = !current.is_empty() && !installed.iter().any(|known| known.command == current);
    row("Editor", move |_, _| {
        let automatic = Button::new("editor-automatic")
            .label("Automatic")
            .selected(current.is_empty())
            .on_click(|_, window, cx| change(json!({ "editor": "" }), window, cx));
        let known = installed.iter().map(|known| {
            let command = known.command;
            Button::new(SharedString::from(format!("editor-{command}")))
                .label(known.name)
                .selected(current == command)
                .on_click(move |_, window, cx| change(json!({ "editor": command }), window, cx))
        });
        let (text, command) = (current.clone(), current.clone());
        let other = Button::new("editor-command")
            .label(if custom { text } else { "Command…".to_owned() })
            .selected(custom)
            .on_click(move |_, window, cx| {
                dialogs::editor_command(&command, window, cx, |text| Request::ChangeSettings {
                    origin: origin(),
                    changes: json!({ "editor": text }),
                })
            });
        let buttons = std::iter::once(automatic).chain(known).chain(std::iter::once(other));
        ButtonGroup::new("editor").outline().small().children(buttons)
    })
    .description(
        "Opens the folders of Open in editor. Automatic is VS Code if it is installed, else Cursor, Zed or \
         Sublime Text, else Finder.",
    )
}

/// The memory page: whether it is on, what learns from work, and which
/// backend and model read the memories.
pub fn memory(settings: &Settings, backends: &[BackendInfo]) -> SettingPage {
    let memory = settings.memory.clone();
    let backends = backends.to_vec();
    let backend_row = {
        let (backends, current) = (backends.clone(), memory.backend.clone());
        row("Backend", move |_, _| {
            let buttons = backends.iter().map(|backend| {
                let (name, model) = (backend.name.clone(), backend.default_model.clone());
                let model = model.or_else(|| backend.models.first().cloned()).unwrap_or_default();
                Button::new(SharedString::from(format!("memory-backend-{name}")))
                    .label(name.clone())
                    .selected(name == current)
                    // Another backend has other models: the first one of it is chosen.
                    .on_click(move |_, window, cx| {
                        change(json!({ "memory": { "backend": name, "model": model } }), window, cx)
                    })
            });
            ButtonGroup::new("memory-backend").outline().small().children(buttons)
        })
        .description("Which program runs the model. Backends are set up in their own page.")
    };
    let models: Vec<String> =
        backends.iter().find(|b| b.name == memory.backend).map(|b| b.models.clone()).unwrap_or_default();
    let current = memory.model.clone();
    let model_row = row("Model", move |_, _| {
        if models.is_empty() {
            return div().text_sm().child(current.clone()).into_any_element();
        }
        let buttons = models.iter().map(|model| {
            let value = model.clone();
            Button::new(SharedString::from(format!("memory-model-{value}")))
                .label(value.clone())
                .selected(value == current)
                .on_click(move |_, window, cx| change(json!({ "memory": { "model": value } }), window, cx))
        });
        ButtonGroup::new("memory-model").outline().small().children(buttons).into_any_element()
    })
    .description("The model that reads memories, and proposes them.");
    SettingPage::new("Memory").icon(IconName::BookOpen).groups([
        SettingGroup::new().title("Memory").items([
            switch("memory-enabled", "Remember", memory.enabled, |on| json!({ "memory": { "enabled": on } }))
                .description(
                    "What agents should know about each project: decisions, conventions and gotchas. \
                     Agents read it when they start.",
                ),
            switch(
                "memory-extract",
                "Learn from finished work",
                memory.extract,
                |on| json!({ "memory": { "extract": on } }),
            )
            .description("When work ends, an agent proposes what is worth keeping. You approve it first."),
            switch(
                "memory-model-search",
                "Search with a model",
                memory.model_search,
                |on| json!({ "memory": { "model_search": on } }),
            )
            .description(
                "When the words of a search find little, a model reads the memories. It takes seconds.",
            ),
        ]),
        SettingGroup::new().title("Model").items([backend_row, model_row]),
    ])
}

/// Exports the configuration to a file that the user picks.
fn export(window: &mut Window, cx: &mut App) {
    Core::perform(Request::ExportConfig, window, cx, |reply, window, cx| {
        let Reply::Text(text) = reply else { return };
        let picked = cx.prompt_for_new_path(&home(), Some("better-code.yml"));
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(path))) = picked.await else { return };
                if let Err(e) = std::fs::write(&path, text).map_err(anyhow::Error::from) {
                    let _ = cx.update(|window, cx| show_error(&e, window, cx));
                }
            })
            .detach();
    });
}

/// Reads a configuration file that the user picks.
fn import(window: &mut Window, cx: &mut App) {
    let options =
        PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) };
    let picked = cx.prompt_for_paths(options);
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first().cloned() else { return };
            let read = std::fs::read_to_string(&path).map_err(anyhow::Error::from);
            let _ = cx.update(|window, cx| match read {
                Ok(text) => apply_import(text, window, cx),
                Err(e) => show_error(&e, window, cx),
            });
        })
        .detach();
}

/// The core takes the parts that it can; what it cannot apply is said.
fn apply_import(text: String, window: &mut Window, cx: &mut App) {
    let request = Request::ImportConfig { origin: origin(), text };
    Core::perform(request, window, cx, |reply, window, cx| {
        let Reply::Imported(imported) = reply else { return };
        if !imported.missing_projects.is_empty() {
            let names = imported.missing_projects.join(", ");
            let text = format!("These projects are not here, so their settings were not applied: {names}.");
            window.push_notification(Notification::warning(text), cx);
        }
    });
}
