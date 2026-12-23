//! `bcode backends`: what runs agents.

use anyhow::{Context, Result, bail, ensure};
use bc_client::call;
use bc_proto::{BackendInfo, Reply, Request};
use serde_json::Value;

use crate::args;
use crate::input::piped;
use crate::output::{Cell, print_json, print_table, say};

pub fn run(command: args::Backends) -> Result<()> {
    match command {
        args::Backends::Ls { json } => ls(json),
        args::Backends::Add { name, preset } => {
            let input = if preset.is_none() { piped()? } else { None };
            let (spec, from) = match input {
                Some(spec) => (parse(&spec)?, "its spec".to_owned()),
                None => {
                    let preset = preset.unwrap_or_else(|| name.clone());
                    let presets = bc_agents::presets();
                    ensure!(
                        presets.contains_key(&*preset),
                        "there is no preset \"{preset}\"; use --preset with one of {}, or give a spec as JSON in the standard input",
                        presets.keys().copied().collect::<Vec<_>>().join(", ")
                    );
                    let from = format!("the preset {preset}");
                    (Value::String(preset), from)
                }
            };
            call(&Request::SetBackend { name: name.clone(), spec: Some(spec) })?;
            say(&format!("backend {name} set from {from}"));
            Ok(())
        }
        args::Backends::Show { name } => {
            let Reply::Backends(backends) = call(&Request::Backends)? else { bail!("unexpected reply") };
            let backend = backends.into_iter().find(|backend| backend.name == name);
            let backend = backend
                .with_context(|| format!("there is no backend \"{name}\"; see `bcode backends ls`"))?;
            let spec = backend.spec.with_context(|| format!("{name} is always there, and has no spec"))?;
            print_json(&spec)
        }
        args::Backends::Presets => print_json(&bc_agents::presets()),
        args::Backends::Rm { name } => {
            call(&Request::SetBackend { name, spec: None })?;
            Ok(())
        }
    }
}

fn parse(spec: &str) -> Result<Value> {
    let spec: Value = serde_json::from_str(spec).context("the spec in the standard input is not JSON")?;
    ensure!(spec.is_object(), "the spec must be a JSON object, like {{\"command\": \"tool\"}}");
    Ok(spec)
}

fn ls(json: bool) -> Result<()> {
    let Reply::Backends(backends) = call(&Request::Backends)? else { bail!("unexpected reply") };
    if json {
        return print_json(&backends);
    }
    print_table(["NAME", "MODELS", "EFFORTS"], backends.iter().map(row).collect())
}

fn row(backend: &BackendInfo) -> [Cell; 3] {
    [
        (&*backend.name).into(),
        values(&backend.models, backend.default_model.as_deref()).into(),
        values(&backend.efforts, backend.default_effort.as_deref()).into(),
    ]
}

/// The default one goes first, marked.
fn values(all: &[String], default: Option<&str>) -> String {
    let first = default.map(|value| format!("{value} (default)"));
    let rest = all.iter().filter(|value| Some(&***value) != default).cloned();
    first.into_iter().chain(rest).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_goes_first() {
        let all = ["low".to_owned(), "high".to_owned()];
        assert_eq!(values(&all, Some("high")), "high (default), low");
        assert_eq!(values(&all, Some("own")), "own (default), low, high");
        assert_eq!(values(&all, None), "low, high");
        assert_eq!(values(&[], None), "");
    }

    #[test]
    fn specs_are_objects() {
        assert_eq!(parse(" {\"command\": \"x\"}\n").unwrap()["command"], "x");
        assert!(parse("{").unwrap_err().to_string().contains("not JSON"));
        assert!(parse("\"codex\"").unwrap_err().to_string().contains("JSON object"));
    }
}
