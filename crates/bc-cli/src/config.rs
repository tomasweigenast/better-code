//! `bcode config`: how a project wants the work in it.

use std::io::{self, IsTerminal};

use anyhow::{Context, Result, bail, ensure};
use bc_client::Client;
use bc_proto::{AgentChoice, MessagesBy, ProjectConfig, Reply, Request, Step, StepKind};
use clap::ValueEnum;

use crate::args::{self, CheckKind, Checks, Choice, ConfigCommand, Key, ProjectSettings, Spot};
use crate::input::{origin, value};
use crate::output::{Cell, Style, confirm, print, print_json, print_table, print_whole_table};
use crate::projects::{current, snapshot};
use crate::queue::first_line;
use crate::settings;

type Groups = Vec<Vec<Step>>;

pub fn run(args: args::Config) -> Result<()> {
    let command = match args.command {
        Some(ConfigCommand::General { command }) => return settings::general(command),
        Some(ConfigCommand::Prompts { command }) => return settings::prompts(command),
        Some(ConfigCommand::Export(to)) => return settings::export(to.file.as_deref()),
        Some(ConfigCommand::Import { file }) => return settings::import(&file),
        Some(ConfigCommand::Project(command)) => command,
        None => ProjectSettings::Show { json: args.json },
    };
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let project = current(&mut client, &snapshot, args.project.clone())?;
    let mut config = project.config;
    let mut list = show as fn(&ProjectConfig) -> Result<()>;
    match command {
        ProjectSettings::Show { json: true } => return print_json(&config),
        ProjectSettings::Show { json: false } => return show(&config),
        ProjectSettings::Set { key, value: text } => set(&mut config, key, value(text)?.trim())?,
        ProjectSettings::Reset { key: Some(key), .. } => reset(&mut config, key),
        ProjectSettings::Reset { key: None, yes } => {
            if !yes {
                ensure!(io::stdin().is_terminal(), "pass --yes to reset all, or say which setting");
                let question = format!("Reset all the settings of \"{}\", also its checks?", project.name);
                if !confirm(&question, false)? {
                    return Ok(());
                }
            }
            config = ProjectConfig::default();
        }
        ProjectSettings::Checks { command } => {
            list = list_checks;
            match command.unwrap_or(Checks::Ls) {
                Checks::Ls => return list_checks(&config),
                command => change_checks(&mut config.checks, command)?,
            }
        }
    }
    let request = Request::SetConfig { origin: origin(args.project)?, project: project.id, config };
    let Reply::Project(project) = client.request(&request)? else { bail!("unexpected reply") };
    list(&project.config)
}

fn show(config: &ProjectConfig) -> Result<()> {
    let rows = Key::value_variants().iter().filter_map(|key| {
        let shown = key.to_possible_value()?;
        let help = shown.get_help().map(ToString::to_string).unwrap_or_default();
        Some([shown.get_name().into(), get(config, *key).into(), Cell::new(help, Style::Dim)])
    });
    print_whole_table(["KEY", "VALUE", ""], rows.collect())
}

fn get(config: &ProjectConfig, key: Key) -> String {
    let switch = |on| if on { "on".to_owned() } else { "off".to_owned() };
    let named = |name: &Option<String>| name.clone().unwrap_or_else(|| "default".into());
    match key {
        Key::MaxRounds => config.max_rounds.to_string(),
        Key::AutoApprove => switch(config.auto_approve),
        Key::Commit => switch(config.commit),
        Key::Clear => switch(config.clear),
        Key::Next => switch(config.next),
        Key::Messages => match config.messages {
            MessagesBy::Agent => "agent".into(),
            MessagesBy::Session => "session".into(),
            MessagesBy::User => "user".into(),
        },
        Key::MessagesBackend => named(&config.writer.backend),
        Key::MessagesModel => named(&config.writer.model),
        Key::MessagesEffort => named(&config.writer.effort),
        Key::Guard => switch(config.guard),
        Key::ReadGuard => config.read_guard.map_or("off".into(), |lines| lines.to_string()),
        Key::CompactAbove => config.compact_above.map_or("off".into(), |percent| format!("{percent}%")),
        Key::Checks if config.checks.is_empty() => "none".into(),
        Key::Checks => {
            let group = |steps: &Vec<Step>| steps.iter().map(|s| &*s.name).collect::<Vec<_>>().join(" + ");
            config.checks.iter().map(group).collect::<Vec<_>>().join(", then ")
        }
    }
}

fn set(config: &mut ProjectConfig, key: Key, text: &str) -> Result<()> {
    match key {
        Key::MaxRounds => config.max_rounds = text.parse().context("max-rounds is a number, like 2")?,
        Key::AutoApprove => config.auto_approve = switch(text)?,
        Key::Commit => config.commit = switch(text)?,
        Key::Clear => config.clear = switch(text)?,
        Key::Next => config.next = switch(text)?,
        Key::Messages => {
            config.messages = match text {
                "agent" => MessagesBy::Agent,
                "session" => MessagesBy::Session,
                "user" => MessagesBy::User,
                _ => bail!("messages is agent, session or user"),
            }
        }
        // The models of one are not the ones of another.
        Key::MessagesBackend => {
            config.writer = AgentChoice { backend: name(text), ..AgentChoice::default() };
        }
        Key::MessagesModel => config.writer.model = name(text),
        Key::MessagesEffort => config.writer.effort = name(text),
        Key::Guard => config.guard = switch(text)?,
        Key::ReadGuard => {
            let lines = || text.parse().context("read-guard is a number of lines, like 350, or off");
            config.read_guard = if text == "off" { None } else { Some(lines()?) };
        }
        Key::CompactAbove => {
            let number = text.strip_suffix('%').unwrap_or(text);
            let percent = || number.parse().context("compact-above is a percentage, like 50, or off");
            config.compact_above = if text == "off" { None } else { Some(percent()?) };
        }
        Key::Checks => {
            config.checks = serde_json::from_str(text).context(
                "the checks are a list of groups, like [[{\"name\": \"lint\", \"kind\": \"custom\", \"prompt\": \"Run it\"}]]",
            )?;
        }
    }
    Ok(())
}

fn name(text: &str) -> Option<String> {
    Some(text.to_owned()).filter(|text| !text.is_empty() && text != "default")
}

fn switch(text: &str) -> Result<bool> {
    match text {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => bail!("\"{text}\" is not on or off"),
    }
}

fn reset(config: &mut ProjectConfig, key: Key) {
    let default = ProjectConfig::default();
    match key {
        Key::MaxRounds => config.max_rounds = default.max_rounds,
        Key::AutoApprove => config.auto_approve = default.auto_approve,
        Key::Commit => config.commit = default.commit,
        Key::Clear => config.clear = default.clear,
        Key::Next => config.next = default.next,
        Key::Messages => config.messages = default.messages,
        Key::MessagesBackend => config.writer = default.writer,
        Key::MessagesModel => config.writer.model = default.writer.model,
        Key::MessagesEffort => config.writer.effort = default.writer.effort,
        Key::Guard => config.guard = default.guard,
        Key::ReadGuard => config.read_guard = default.read_guard,
        Key::CompactAbove => config.compact_above = default.compact_above,
        Key::Checks => config.checks = default.checks,
    }
}

fn list_checks(config: &ProjectConfig) -> Result<()> {
    if config.checks.is_empty() {
        return print("no checks\n");
    }
    let rows = config.checks.iter().zip(1..).flat_map(|(steps, group)| {
        steps.iter().enumerate().map(move |(i, step)| {
            let group: usize = group;
            // Once for each group, to see them as such.
            let group = if i == 0 { group.to_string() } else { String::new() };
            let edits = if step.edits { ", edits" } else { "" };
            [
                group.into(),
                (&*step.name).into(),
                format!("{}{edits}", kind_name(step.kind)).into(),
                runner(&step.choice).into(),
                first_line(&step.prompt).into(),
            ]
        })
    });
    print_table(["GROUP", "NAME", "KIND", "AGENT", "PROMPT"], rows.collect())
}

fn kind_name(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Review => "review",
        StepKind::Tests => "tests",
        StepKind::Custom => "custom",
    }
}

fn runner(choice: &AgentChoice) -> String {
    let parts = [&choice.backend, &choice.model, &choice.effort].into_iter().flatten();
    let parts: Vec<_> = parts.map(String::as_str).collect();
    if parts.is_empty() { "default".into() } else { parts.join(" ") }
}

fn change_checks(checks: &mut Groups, command: Checks) -> Result<()> {
    match command {
        Checks::Ls => {}
        Checks::Add { name, kind, prompt, edits, spot, choice } => {
            let kind = match (kind, &*name) {
                (Some(kind), _) => step_kind(kind),
                (None, "review") if prompt.is_none() => StepKind::Review,
                (None, "tests") if prompt.is_none() => StepKind::Tests,
                (None, _) => StepKind::Custom,
            };
            let mut step = Step { name, edits, ..Step::new(kind) };
            change_choice(&mut step.choice, choice);
            if let Some(prompt) = prompt {
                step.prompt = value(prompt)?.trim().into();
            }
            put(checks, step, &spot)?;
        }
        Checks::Edit { name, rename, kind, prompt, edits, no_edits, choice } => {
            let (group, i) = find(checks, &name)?;
            let step = &mut checks[group][i];
            if let Some(kind) = kind.map(step_kind) {
                step.kind = kind;
                if kind != StepKind::Custom {
                    // The others have none of their own.
                    (step.prompt, step.edits) = Default::default();
                }
            }
            if let Some(name) = rename {
                step.name = name;
            }
            if let Some(prompt) = prompt {
                step.prompt = value(prompt)?.trim().into();
            }
            step.edits = (step.edits || edits) && !no_edits;
            change_choice(&mut step.choice, choice);
        }
        Checks::Move { name, spot } => {
            let beside = spot.with.as_ref().or(spot.before.as_ref());
            ensure!(beside != Some(&name), "\"{name}\" can't go beside itself");
            let step = take(checks, &name)?;
            put(checks, step, &spot)?;
        }
        Checks::Rm { name } => {
            take(checks, &name)?;
        }
    }
    Ok(())
}

fn step_kind(kind: CheckKind) -> StepKind {
    match kind {
        CheckKind::Review => StepKind::Review,
        CheckKind::Tests => StepKind::Tests,
        CheckKind::Custom => StepKind::Custom,
    }
}

/// An empty text means the default.
fn change_choice(choice: &mut AgentChoice, args: Choice) {
    let change = |old: &mut Option<String>, new: Option<String>| {
        if let Some(new) = new {
            *old = Some(new).filter(|new| !new.is_empty());
        }
    };
    change(&mut choice.backend, args.backend);
    change(&mut choice.model, args.model);
    change(&mut choice.effort, args.effort);
}

fn put(checks: &mut Groups, step: Step, spot: &Spot) -> Result<()> {
    match (&spot.with, &spot.before) {
        (Some(name), _) => {
            let (group, _) = find(checks, name)?;
            checks[group].push(step);
        }
        (None, Some(name)) => {
            let (group, _) = find(checks, name)?;
            checks.insert(group, vec![step]);
        }
        (None, None) => checks.push(vec![step]),
    }
    Ok(())
}

/// Removes a check, and its group if it was alone.
fn take(checks: &mut Groups, name: &str) -> Result<Step> {
    let (group, i) = find(checks, name)?;
    let step = checks[group].remove(i);
    checks.retain(|group| !group.is_empty());
    Ok(step)
}

/// Its group, and its position there.
fn find(checks: &Groups, name: &str) -> Result<(usize, usize)> {
    let mut all = checks.iter().enumerate().flat_map(|(g, steps)| (0..steps.len()).map(move |i| (g, i)));
    all.find(|(group, i)| checks[*group][*i].name == name)
        .with_context(|| format!("there is no check \"{name}\"; see `bcode config checks`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(checks: &Groups) -> String {
        get(&ProjectConfig { checks: checks.clone(), ..Default::default() }, Key::Checks)
    }

    #[test]
    fn what_is_shown_can_be_set() {
        let mut config = ProjectConfig::default();
        for (key, text, shown) in [
            (Key::MaxRounds, "0", "0"),
            (Key::AutoApprove, "yes", "on"),
            (Key::Commit, "off", "off"),
            (Key::Messages, "session", "session"),
            (Key::MessagesModel, "opus", "opus"),
            (Key::MessagesBackend, "codex", "codex"),
            (Key::MessagesModel, "", "default"),
            (Key::MessagesEffort, "low", "low"),
            (Key::ReadGuard, "500", "500"),
            (Key::ReadGuard, "off", "off"),
            (Key::CompactAbove, "70%", "70%"),
            (Key::CompactAbove, "off", "off"),
            (Key::Checks, "[]", "none"),
        ] {
            set(&mut config, key, text).unwrap();
            assert_eq!(get(&config, key), shown);
        }
        for key in Key::value_variants() {
            reset(&mut config, *key);
        }
        assert_eq!(config, ProjectConfig::default());
    }

    #[test]
    fn wrong_values_say_what_is_right() {
        let error = |key, text| set(&mut ProjectConfig::default(), key, text).unwrap_err().to_string();
        assert_eq!(error(Key::Clear, "maybe"), "\"maybe\" is not on or off");
        assert_eq!(error(Key::Messages, "me"), "messages is agent, session or user");
        assert!(error(Key::MaxRounds, "-1").contains("is a number"));
        assert!(error(Key::ReadGuard, "many").contains("or off"));
        assert!(error(Key::CompactAbove, "300").contains("percentage"));
        assert!(error(Key::Checks, "[{}]").contains("a list of groups"));
    }

    #[test]
    fn checks_go_where_they_are_told() {
        let mut checks = ProjectConfig::default().checks;
        let spot = |with: Option<&str>, before: Option<&str>| Spot {
            with: with.map(Into::into),
            before: before.map(Into::into),
        };
        let step = |name: &str| Step { name: name.into(), ..Step::new(StepKind::Custom) };
        put(&mut checks, step("a"), &spot(Some("review"), None)).unwrap();
        put(&mut checks, step("b"), &spot(None, Some("tests"))).unwrap();
        put(&mut checks, step("c"), &spot(None, None)).unwrap();
        assert_eq!(names(&checks), "review + a, then b, then tests, then c");
        change_checks(&mut checks, Checks::Move { name: "b".into(), spot: spot(Some("c"), None) }).unwrap();
        assert_eq!(names(&checks), "review + a, then tests, then c + b");
        let itself = Checks::Move { name: "b".into(), spot: spot(Some("b"), None) };
        assert!(change_checks(&mut checks, itself).unwrap_err().to_string().contains("beside itself"));
        let error = put(&mut checks, step("d"), &spot(Some("nope"), None)).unwrap_err().to_string();
        assert_eq!(error, "there is no check \"nope\"; see `bcode config checks`");
    }
}
