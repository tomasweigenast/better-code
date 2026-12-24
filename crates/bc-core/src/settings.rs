//! What the user sets for all projects: the settings, the prompts, the backends
//! and the workflow of each project, exported and imported as YAML. Retention
//! of the data is here too.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bc_agents::{Prompts, Registry, presets, validate_name};
use bc_domain::memory::USES_KEPT;
use bc_domain::settings as rules;
use bc_proto::{
    Change, Imported, Origin, Preset, Project, ProjectConfig, PromptInfo, Retention, Settings, now,
};
use bc_store::{ConfigImport, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agents::parse;
use crate::{Core, log};

const DAY: i64 = 24 * 3600 * 1000;
/// How often the retention is looked at while the core runs; it is applied
/// once a day.
const LOOK: Duration = Duration::from_secs(3600);
const EVERY: Duration = Duration::from_secs(24 * 3600);

/// The version of the export. Others are refused.
const VERSION: u32 = 1;

/// How long an agent may be silent: the config's, if it says so, else the
/// settings' minutes. Zero is never.
pub(crate) fn idle_of(config: Option<Duration>, minutes: u32) -> Option<Duration> {
    if let Some(idle) = config {
        return (!idle.is_zero()).then_some(idle);
    }
    match minutes {
        0 => None,
        minutes => Some(Duration::from_secs(u64::from(minutes) * 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_comes_from_the_settings_unless_the_config_says_otherwise() {
        assert_eq!(idle_of(None, 0), None, "0 minutes is for ever");
        assert_eq!(idle_of(None, 10), Some(Duration::from_secs(600)));
        assert_eq!(idle_of(Some(Duration::from_secs(3)), 10), Some(Duration::from_secs(3)));
        assert_eq!(idle_of(Some(Duration::ZERO), 10), None, "a config of zero is for ever too");
    }
}

/// The settings as they were saved. Damaged ones are replaced by the defaults.
pub(crate) fn load(store: &Store) -> Result<Settings> {
    let Some(saved) = store.saved_settings()? else { return Ok(Settings::default()) };
    Ok(serde_json::from_value(saved).unwrap_or_else(|e| {
        log!("the saved settings are damaged, the defaults are used: {e}");
        Settings::default()
    }))
}

/// Deletes what is older than the retention says. 0 keeps it for ever.
pub(crate) fn retain(store: &Store, settings: &Settings) {
    let now = now();
    let Retention { log_days, transcript_days } = settings.retention;
    if log_days > 0
        && let Err(e) = store.prune_events(now - i64::from(log_days) * DAY)
    {
        log!("pruning the activity log: {e:#}");
    }
    if transcript_days > 0
        && let Err(e) = store.forget_agents(now - i64::from(transcript_days) * DAY)
    {
        log!("pruning the agents: {e:#}");
    }
    if let Err(e) = store.prune_memory_uses(now - USES_KEPT.as_millis() as i64) {
        log!("pruning the uses of the memories: {e:#}");
    }
}

/// Applies the retention once a day while the core runs.
pub(crate) fn spawn_retention(core: &Arc<Core>) {
    let weak = Arc::downgrade(core);
    let spawned = thread::Builder::new().name("retention".into()).spawn(move || {
        let mut last = Instant::now();
        loop {
            thread::sleep(LOOK);
            let Some(core) = weak.upgrade() else { return };
            if last.elapsed() >= EVERY {
                last = Instant::now();
                retain(&core.store, &core.settings());
            }
        }
    });
    if let Err(e) = spawned {
        log!("the retention is not applied while the core runs: {e}");
    }
}

/// What an export is: all of it, or the parts that an import replaces.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<Settings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backends: Option<BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompts: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    projects: Option<BTreeMap<String, ProjectConfig>>,
}

impl Core {
    pub(crate) fn settings(&self) -> Settings {
        self.state().snapshot.settings.clone()
    }

    /// The names of the backends that can run, Claude Code among them.
    fn backend_names(&self) -> Result<Vec<String>> {
        Ok(self.registry()?.names().map(str::to_owned).collect())
    }

    /// Only for the user. All of the changes, or none.
    pub(crate) fn change_settings(self: &Arc<Self>, origin: &Origin, changes: &Value) -> Result<Settings> {
        self.only_user(origin)?;
        let current = self.settings();
        let settings = rules::merge(&current, changes)?;
        rules::validate(&settings, &self.backend_names()?)?;
        self.store.save_settings(&serde_json::to_value(&settings)?)?;
        self.publish(&mut self.state(), Change::Settings(settings.clone()));
        if settings.retention != current.retention {
            retain(&self.store, &settings);
        }
        self.follow_memory_settings();
        Ok(settings)
    }

    /// The prompts, with the ones that the user changed. An override that does
    /// not work any more says why, and the default is used.
    pub(crate) fn prompt_list(&self) -> Result<Vec<PromptInfo>> {
        let overrides = self.store.prompt_overrides()?;
        Ok(Prompts::list()
            .iter()
            .map(|prompt| {
                let text = overrides.get(prompt.key).cloned();
                let problem = text
                    .as_deref()
                    .and_then(|text| Prompts::validate(prompt.key, text).err())
                    .map(|e| format!("{e:#}"));
                PromptInfo {
                    key: prompt.key.into(),
                    description: prompt.description.into(),
                    default: prompt.default.into(),
                    text,
                    variables: prompt.variables.iter().map(|name| (*name).into()).collect(),
                    problem,
                }
            })
            .collect())
    }

    /// Only for the user. Without a text, the default is back. Refused if the
    /// text would not work.
    pub(crate) fn set_prompt(&self, origin: &Origin, key: &str, text: Option<&str>) -> Result<()> {
        self.only_user(origin)?;
        match text {
            Some(text) => Prompts::validate(key, text)?,
            None => ensure!(Prompts::get(key).is_some(), "unknown prompt \"{key}\""),
        }
        self.store.set_prompt_override(key, text)
    }

    pub(crate) fn presets(&self) -> Result<Vec<Preset>> {
        presets()
            .into_iter()
            .map(|(name, spec)| Ok(Preset { name: name.into(), spec: serde_json::to_value(spec)? }))
            .collect()
    }

    /// The settings, backends, prompts and the workflow of each project, as YAML.
    pub(crate) fn export_config(&self) -> Result<String> {
        let (settings, projects) = {
            let state = self.state();
            let projects: BTreeMap<String, ProjectConfig> =
                state.snapshot.projects.iter().map(|p| (p.name.clone(), p.config.clone())).collect();
            (state.snapshot.settings.clone(), projects)
        };
        let document = Document {
            version: VERSION,
            settings: Some(settings),
            backends: Some(self.store.backends()?),
            prompts: Some(self.store.prompt_overrides()?.into_iter().collect()),
            projects: Some(projects),
        };
        Ok(serde_saphyr::to_string(&document)?)
    }

    /// Only for the user. Every part that the text has replaces what there is.
    /// Everything is checked before anything changes, and it is saved at once.
    pub(crate) fn import_config(self: &Arc<Self>, origin: &Origin, text: &str) -> Result<Imported> {
        self.only_user(origin)?;
        let document: Document =
            serde_saphyr::from_str(text).context("this is not a configuration of better-code")?;
        ensure!(
            document.version == VERSION,
            "the configuration is version {}, and this better-code reads version {VERSION}",
            document.version
        );
        // The backends that there will be, checked as they are used.
        let names = match &document.backends {
            Some(backends) => {
                for name in backends.keys() {
                    validate_name(name)?;
                }
                let specs = parse(backends.clone())?;
                Registry::new(specs)?
                    .with_claude(self.config.claude.clone())
                    .names()
                    .map(str::to_owned)
                    .collect()
            }
            None => self.backend_names()?,
        };
        let settings = match &document.settings {
            Some(settings) => settings.clone(),
            None => self.settings(),
        };
        // What goes must not be in use: that is said before anything else is checked.
        if let Some(backends) = &document.backends {
            let current = self.store.backends()?;
            let state = self.state();
            for name in current.keys().filter(|name| !backends.contains_key(*name)) {
                crate::agents::check_backend_free(&state, name, &settings)?;
            }
        }
        rules::validate(&settings, &names)?;
        for (key, text) in document.prompts.iter().flatten() {
            Prompts::validate(key, text)?;
        }
        let mut projects = vec![];
        let mut missing = vec![];
        for (name, config) in document.projects.clone().unwrap_or_default() {
            let config =
                bc_domain::config::check(config).with_context(|| format!("the workflow of {name}"))?;
            match self.project_named(&name) {
                Some(project) => projects.push((project.id, config)),
                None => missing.push(name),
            }
        }
        let import = ConfigImport {
            settings: match &document.settings {
                Some(settings) => Some(serde_json::to_value(settings)?),
                None => None,
            },
            backends: document.backends,
            prompts: document.prompts,
            projects: projects.clone(),
        };
        self.store.import_config(&import)?;
        self.publish_imported(document.settings.as_ref(), &projects);
        if let Some(settings) = &document.settings {
            retain(&self.store, settings);
        }
        self.follow_memory_settings();
        Ok(Imported { missing_projects: missing })
    }

    /// The project with that name, whatever its case.
    fn project_named(&self, name: &str) -> Option<Project> {
        let state = self.state();
        state.snapshot.projects.iter().find(|p| p.name.to_lowercase() == name.to_lowercase()).cloned()
    }

    fn publish_imported(&self, settings: Option<&Settings>, projects: &[(i64, ProjectConfig)]) {
        let mut state = self.state();
        if let Some(settings) = settings {
            self.publish(&mut state, Change::Settings(settings.clone()));
        }
        for (id, config) in projects {
            let Some(old) = state.snapshot.project(*id).cloned() else { continue };
            self.publish(&mut state, Change::Project(Project { config: config.clone(), ..old }));
        }
    }
}
