//! The configuration that is exported and imported, and the prompts that the
//! user changed.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use bc_proto::{ProjectConfig, ProjectId};
use serde_json::Value;

use crate::workflow::CONFIG;
use crate::{Store, removed};

/// The settings in `settings`.
pub(crate) const SETTINGS: &str = "settings";

/// What an import replaces. A section that is `None` stays as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigImport {
    pub settings: Option<Value>,
    pub backends: Option<BTreeMap<String, Value>>,
    /// Replaces every prompt that the user changed.
    pub prompts: Option<BTreeMap<String, String>>,
    /// The workflow of each project that the file names and exists.
    pub projects: Vec<(ProjectId, ProjectConfig)>,
}

impl Store {
    /// The settings as they were saved, if they were.
    pub fn saved_settings(&self) -> Result<Option<Value>> {
        self.setting(SETTINGS)
    }

    pub fn save_settings(&self, settings: &Value) -> Result<()> {
        self.set_setting(SETTINGS, Some(settings))
    }

    /// None goes back to the default.
    pub fn set_prompt_override(&self, key: &str, text: Option<&str>) -> Result<()> {
        let conn = self.conn.lock();
        match text {
            Some(text) => {
                conn.execute("REPLACE INTO prompt_overrides (key, text) VALUES (?1, ?2)", [key, text])
            }
            None => conn.execute("DELETE FROM prompt_overrides WHERE key = ?1", [key]),
        }?;
        Ok(())
    }

    /// Applies all of an import, or none of it.
    pub fn import_config(&self, import: &ConfigImport) -> Result<()> {
        self.write(|db| {
            if let Some(settings) = &import.settings {
                db.execute(
                    "REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                    [SETTINGS, &settings.to_string()],
                )?;
            }
            if let Some(backends) = &import.backends {
                db.execute("DELETE FROM backends", [])?;
                for (name, spec) in backends {
                    db.execute(
                        "INSERT INTO backends (name, spec) VALUES (?1, ?2)",
                        [name, &spec.to_string()],
                    )?;
                }
            }
            if let Some(prompts) = &import.prompts {
                db.execute("DELETE FROM prompt_overrides", [])?;
                for (key, text) in prompts {
                    db.execute("INSERT INTO prompt_overrides (key, text) VALUES (?1, ?2)", [key, text])?;
                }
            }
            for (project, config) in &import.projects {
                let value = serde_json::to_string(config)?;
                let saved = db.execute(
                    "REPLACE INTO project_settings (project, key, value) VALUES (?1, ?2, ?3)",
                    rusqlite::params![project, CONFIG, value],
                );
                match saved {
                    Err(e) if removed(&e) => anyhow::bail!("project {project} was removed"),
                    saved => saved.context("cannot save the workflow of a project")?,
                };
            }
            Ok(())
        })
    }
}
