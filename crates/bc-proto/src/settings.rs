//! What can be changed for all projects.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// The Claude sessions say what they use to the core, which is the only
    /// one that gets it. If the user has their own OpenTelemetry, it stays.
    pub telemetry: bool,
    /// How long an agent may be silent before it is stalled. 0: for ever.
    pub agent_idle_minutes: u32,
    pub retention: Retention,
    pub memory: MemorySettings,
    /// Say when a newer better-code is out. The app asks GitHub once a day;
    /// nothing else is sent.
    pub check_updates: bool,
    /// While something runs, the computer does not go to sleep by itself if it
    /// is plugged in.
    pub keep_awake: bool,
    /// The app plays a short sound when something new waits for the user.
    pub sound: bool,
    /// The editor that "Open in editor" starts, with its arguments: a command
    /// that the folder is added to. Empty is automatic: VS Code if it is
    /// installed, else another known editor, else the system's handler.
    pub editor: String,
    /// Clicking Review opens the review in a window of its own, maximized,
    /// instead of a tab.
    pub review_window: bool,
}

/// 0 keeps it for ever.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Retention {
    /// The activity log.
    pub log_days: u32,
    /// The agents that ended, and what they did. Those of a plan that goes on
    /// stay.
    pub transcript_days: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySettings {
    pub enabled: bool,
    /// An agent looks for memories to propose in the work that ends.
    pub extract: bool,
    /// A model chooses when the words of a search find little.
    pub model_search: bool,
    /// Who does both.
    pub backend: String,
    pub model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            telemetry: true,
            agent_idle_minutes: 10,
            retention: Retention::default(),
            memory: MemorySettings::default(),
            check_updates: true,
            keep_awake: false,
            sound: true,
            editor: String::new(),
            review_window: false,
        }
    }
}

impl Default for Retention {
    fn default() -> Self {
        Self { log_days: 90, transcript_days: 30 }
    }
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            extract: true,
            model_search: true,
            backend: "claude".into(),
            model: "haiku".into(),
        }
    }
}

/// Something that agents are told, which the user can write in another way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptInfo {
    pub key: String,
    /// What it is for.
    pub description: String,
    pub default: String,
    /// What the user wrote instead.
    pub text: Option<String>,
    /// What it can mention, as `{{ name }}`.
    pub variables: Vec<String>,
    /// Why `text` is not used, if it is not.
    pub problem: Option<String>,
}

/// What [`crate::Request::ImportConfig`] could not apply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imported {
    /// Those that don't exist here.
    pub missing_projects: Vec<String>,
}

/// A backend that is ready to use, by its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub spec: Value,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn saved_settings_without_check_updates_still_load_and_check() {
        let saved: Settings = serde_json::from_value(json!({"telemetry": false})).unwrap();
        assert!(saved.check_updates, "the default is on");
        assert!(!saved.telemetry);
    }
}
