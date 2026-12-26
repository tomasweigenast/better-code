//! `bcode config` for what is not of a project: the settings of all, the prompts,
//! and taking everything to another place.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use bc_client::call;
use bc_proto::{PromptInfo, Reply, Request, Settings};
use clap::ValueEnum;
use serde_json::{Value, json};

use crate::args::{General, GeneralKey, Prompts};
use crate::input::{self, origin, piped};
use crate::output::{Cell, Style, print, print_json, print_table, print_text, print_whole_table, say};

pub fn general(command: Option<General>) -> Result<()> {
    let settings = match command.unwrap_or(General::Show { json: false }) {
        General::Show { json } => {
            let settings = settings()?;
            if json {
                return print_json(&settings);
            }
            settings
        }
        General::Set { key, value } => change(at(key, parse(key, value.trim())?))?,
        General::Reset { key } => change(at(key, get(&Settings::default(), key)?))?,
    };
    let rows = GeneralKey::value_variants().iter().map(|key| {
        let name = key.to_possible_value();
        let help = name.as_ref().and_then(|name| name.get_help()).map(ToString::to_string);
        let name = name.map(|name| name.get_name().to_owned()).unwrap_or_default();
        Ok([
            name.into(),
            shown(&get(&settings, *key)?).into(),
            Cell::new(help.unwrap_or_default(), Style::Dim),
        ])
    });
    print_whole_table(["KEY", "VALUE", ""], rows.collect::<Result<_>>()?)
}

pub fn settings() -> Result<Settings> {
    match call(&Request::Settings)? {
        Reply::Settings(settings) => Ok(settings),
        _ => bail!("unexpected reply"),
    }
}

pub fn change(changes: Value) -> Result<Settings> {
    match call(&Request::ChangeSettings { origin: origin(None)?, changes })? {
        Reply::Settings(settings) => Ok(settings),
        _ => bail!("unexpected reply"),
    }
}

/// Where it is in the settings.
fn pointer(key: GeneralKey) -> &'static str {
    match key {
        GeneralKey::Telemetry => "/telemetry",
        GeneralKey::AgentIdleMinutes => "/agent_idle_minutes",
        GeneralKey::LogDays => "/retention/log_days",
        GeneralKey::TranscriptDays => "/retention/transcript_days",
        GeneralKey::Memory => "/memory/enabled",
        GeneralKey::MemoryExtract => "/memory/extract",
        GeneralKey::MemoryModelSearch => "/memory/model_search",
        GeneralKey::MemoryBackend => "/memory/backend",
        GeneralKey::MemoryModel => "/memory/model",
        GeneralKey::CheckUpdates => "/check_updates",
        GeneralKey::KeepAwake => "/keep_awake",
        GeneralKey::Sound => "/sound",
        GeneralKey::Editor => "/editor",
        GeneralKey::ReviewWindow => "/review_window",
    }
}

/// The settings with only this one.
fn at(key: GeneralKey, value: Value) -> Value {
    let names = pointer(key).trim_start_matches('/').rsplit('/');
    names.fold(value, |value, name| json!({ name: value }))
}

fn get(settings: &Settings, key: GeneralKey) -> Result<Value> {
    let all = serde_json::to_value(settings)?;
    all.pointer(pointer(key)).cloned().context("the settings of the core are not the ones of this version")
}

/// A text that is of the kind of what there is.
fn parse(key: GeneralKey, text: &str) -> Result<Value> {
    Ok(match get(&Settings::default(), key)? {
        Value::Bool(_) => match text {
            "on" | "true" | "yes" => true.into(),
            "off" | "false" | "no" => false.into(),
            _ => bail!("\"{text}\" is not on or off"),
        },
        Value::Number(_) => {
            text.parse::<u32>().ok().with_context(|| format!("\"{text}\" is not a number, like 30"))?.into()
        }
        _ => text.into(),
    })
}

fn shown(value: &Value) -> String {
    match value {
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

pub fn prompts(command: Option<Prompts>) -> Result<()> {
    match command.unwrap_or(Prompts::Ls { json: false }) {
        Prompts::Ls { json: true } => print_json(&all_prompts()?),
        Prompts::Ls { json: false } => {
            let rows = all_prompts()?.into_iter().map(|prompt| {
                let state = match (&prompt.text, &prompt.problem) {
                    (_, Some(_)) => Cell::new("broken", Style::Attention),
                    (Some(_), None) => Cell::new("yours", Style::Active),
                    (None, None) => "".into(),
                };
                [prompt.key.into(), state, Cell::new(prompt.description, Style::Dim)]
            });
            print_table(["KEY", "", "WHAT IT IS"], rows.collect())
        }
        Prompts::Show { key, default } => {
            let prompt = all_prompts()?.into_iter().find(|prompt| prompt.key == key);
            let PromptInfo { default: ours, text, variables, problem, .. } = prompt
                .with_context(|| format!("there is no prompt \"{key}\"; see `bcode config prompts`"))?;
            if !default && let Some(problem) = problem {
                say(&format!("your text is not used: {problem}"));
            }
            if !variables.is_empty() {
                say(&format!("it can use {}", variables.join(", ")));
            }
            print_text(&text.filter(|_| !default).unwrap_or(ours))
        }
        Prompts::Set { key, text } => {
            let text = match text {
                Some(text) => input::value(text)?,
                None => {
                    piped()?.context("the prompt is empty: give its text, or - for the standard input")?
                }
            };
            set_prompt(key, Some(text))
        }
        Prompts::Reset { key } => set_prompt(key, None),
    }
}

fn all_prompts() -> Result<Vec<PromptInfo>> {
    match call(&Request::Prompts)? {
        Reply::Prompts(prompts) => Ok(prompts),
        _ => bail!("unexpected reply"),
    }
}

fn set_prompt(key: String, text: Option<String>) -> Result<()> {
    call(&Request::SetPrompt { origin: origin(None)?, key, text }).map(drop)
}

pub fn export(file: Option<&Path>) -> Result<()> {
    let Reply::Text(text) = call(&Request::ExportConfig)? else { bail!("unexpected reply") };
    let Some(file) = file.filter(|file| *file != Path::new("-")) else { return print(&text) };
    write_private(file, &text).with_context(|| format!("can't write {}", file.display()))?;
    say(&format!("written to {}; it has the environment of the backends, with their keys", file.display()));
    Ok(())
}

/// Only for whoever writes it: there can be keys in it.
fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text.as_bytes())
}

pub fn import(file: &Path) -> Result<()> {
    let text = input::file(file)?;
    let reply = call(&Request::ImportConfig { origin: origin(None)?, text })?;
    let Reply::Imported(imported) = reply else { bail!("unexpected reply") };
    for project in imported.missing_projects {
        say(&format!("there is no project \"{project}\" here: its settings were left out"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_a_setting() {
        for key in GeneralKey::value_variants() {
            let value = get(&Settings::default(), *key).unwrap();
            assert_eq!(parse(*key, &shown(&value)).unwrap(), value, "{key:?}");
            assert_eq!(at(*key, value.clone()).pointer(pointer(*key)), Some(&value), "{key:?}");
        }
    }

    #[test]
    fn wrong_values_say_what_is_right() {
        let error = |key, text| parse(key, text).unwrap_err().to_string();
        assert_eq!(error(GeneralKey::Telemetry, "maybe"), "\"maybe\" is not on or off");
        assert_eq!(error(GeneralKey::LogDays, "-1"), "\"-1\" is not a number, like 30");
    }

    #[test]
    fn every_on_or_off_setting_has_a_key() {
        fn flags(path: String, value: &Value, found: &mut Vec<String>) {
            match value {
                Value::Bool(_) => found.push(path),
                Value::Object(map) => {
                    map.iter().for_each(|(name, value)| flags(format!("{path}/{name}"), value, found))
                }
                _ => {}
            }
        }
        let mut found = vec![];
        flags(String::new(), &serde_json::to_value(Settings::default()).unwrap(), &mut found);
        assert!(found.contains(&"/keep_awake".to_owned()), "the test looks at the right settings");
        for path in found {
            assert!(
                GeneralKey::value_variants().iter().any(|key| pointer(*key) == path),
                "{path} has no key"
            );
        }
    }
}
