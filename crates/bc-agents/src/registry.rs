use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};

use crate::claude;
use crate::run::Request;
use crate::spec::{ExecSpec, Transport};

/// The backend that is always there, and the one used by default.
pub const CLAUDE: &str = "claude";

/// The backends there are: `claude` and those that the user configured.
#[derive(Clone, Debug)]
pub struct Registry {
    claude: Vec<String>,
    specs: BTreeMap<String, ExecSpec>,
}

impl Default for Registry {
    fn default() -> Self {
        Self { claude: vec![CLAUDE.into()], specs: BTreeMap::new() }
    }
}

/// Something that runs agents.
#[derive(Clone, Copy, Debug)]
pub struct Backend<'a> {
    pub name: &'a str,
    pub(crate) kind: Kind<'a>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind<'a> {
    Claude(&'a [String]),
    Exec(&'a ExecSpec),
}

/// What a backend accepts, to choose from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    /// The usual ones: others may work too.
    pub models: Vec<String>,
    pub default_model: Option<String>,
    /// Empty if it has none.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
}

impl Registry {
    pub fn new(specs: BTreeMap<String, ExecSpec>) -> Result<Self> {
        for (name, spec) in &specs {
            validate_name(name)?;
            spec.validate().with_context(|| format!("backend {name}"))?;
            for fallback in &spec.fallback {
                let known = fallback == CLAUDE || specs.contains_key(fallback);
                ensure!(known, "backend {name}: unknown fallback \"{fallback}\"");
            }
        }
        Ok(Self { specs, ..Self::default() })
    }

    /// Another command instead of `claude`, with its first arguments.
    pub fn with_claude(self, command: Vec<String>) -> Self {
        Self { claude: command, ..self }
    }

    /// `claude` first.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(CLAUDE).chain(self.specs.keys().map(String::as_str))
    }

    fn get(&self, name: &str) -> Option<Backend<'_>> {
        if name == CLAUDE {
            return Some(Backend { name: CLAUDE, kind: Kind::Claude(&self.claude) });
        }
        self.specs.get_key_value(name).map(|(name, spec)| Backend { name, kind: Kind::Exec(spec) })
    }

    /// A backend and the ones that take over if it fails, in order. The
    /// fallbacks of those do not count.
    pub fn resolve(&self, name: &str) -> Result<Vec<Backend<'_>>> {
        let Some(backend) = self.get(name) else {
            bail!("unknown backend \"{name}\" (available: {})", self.names().collect::<Vec<_>>().join(", "));
        };
        let fallbacks = match backend.kind {
            Kind::Claude(_) => &[],
            Kind::Exec(spec) => spec.fallback.as_slice(),
        };
        Ok(std::iter::once(backend).chain(fallbacks.iter().filter_map(|name| self.get(name))).collect())
    }

    /// Whether a backend exists and accepts an effort.
    pub fn check(&self, name: &str, effort: Option<&str>) -> Result<()> {
        let chain = self.resolve(name)?;
        let accepted: Vec<&str> = match chain[0].kind {
            Kind::Claude(_) => claude::EFFORTS.to_vec(),
            Kind::Exec(spec) => spec.efforts.iter().map(String::as_str).collect(),
        };
        if let Some(effort) = effort.filter(|effort| !accepted.is_empty() && !accepted.contains(effort)) {
            bail!("backend {name}: unsupported effort \"{effort}\" (allowed: {})", accepted.join(", "));
        }
        Ok(())
    }

    pub fn infos(&self) -> Vec<Info> {
        let strings = |values: &[&str]| values.iter().map(|&value| value.to_owned()).collect::<Vec<_>>();
        let some = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
        let info = |name: &str| match self.specs.get(name) {
            None => Info {
                name: name.into(),
                models: strings(&claude::MODELS),
                default_model: None,
                efforts: strings(&claude::EFFORTS),
                default_effort: None,
            },
            Some(spec) => Info {
                name: name.into(),
                models: some(&spec.model)
                    .filter(|model| !spec.models.contains_key(model))
                    .into_iter()
                    .chain(spec.models.keys().cloned())
                    .collect(),
                default_model: some(&spec.model),
                efforts: match (spec.uses_effort(), spec.efforts.is_empty()) {
                    (false, _) => vec![],
                    (true, true) => strings(&claude::EFFORTS),
                    (true, false) => spec.efforts.clone(),
                },
                default_effort: some(&spec.default_effort),
            },
        };
        self.names().map(info).collect()
    }
}

/// Checks the name of a new backend.
pub fn validate_name(name: &str) -> Result<()> {
    ensure!(name != CLAUDE, "\"claude\" is built in and cannot be redefined");
    let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    ensure!(
        name.len() <= 31 && name.chars().all(valid) && name.starts_with(|c: char| c.is_ascii_alphanumeric()),
        "backend name \"{name}\": use 1 to 31 lowercase letters, digits, - or _, starting with a letter or digit"
    );
    Ok(())
}

impl Backend<'_> {
    /// The model to use, empty for the backend's own. As a fallback, only the
    /// models that it knows count: the others are of the first backend.
    pub(crate) fn model(&self, request: &Request, fallback: bool) -> String {
        let chosen = request.model.as_deref();
        match self.kind {
            Kind::Claude(_) => {
                let known = |model: &&str| claude::MODELS.contains(model) || model.starts_with("claude-");
                chosen.filter(|model| !fallback || known(model)).unwrap_or(&request.role.model).to_owned()
            }
            // The models of the roles are Claude's.
            Kind::Exec(spec) => {
                let known = |model: &&str| spec.models.contains_key(*model) || *model == spec.model;
                let model = chosen.filter(|model| !fallback || known(model)).unwrap_or(&spec.model);
                spec.models.get(model).map_or(model, String::as_str).to_owned()
            }
        }
    }

    /// The effort to use, empty for the backend's own, and whether somebody
    /// chose it for this backend.
    pub(crate) fn effort(&self, request: &Request, fallback: bool) -> Result<(String, bool)> {
        let chosen = request.effort.as_deref();
        let role = request.role.effort.as_str();
        let accepted: &[String] = match self.kind {
            Kind::Claude(_) => {
                let known = |effort: &&str| !fallback || claude::EFFORTS.contains(effort);
                let chosen = chosen.filter(known);
                return Ok((chosen.unwrap_or(role).to_owned(), chosen.is_some()));
            }
            Kind::Exec(spec) => &spec.efforts,
        };
        let accepts = |effort: &str| accepted.is_empty() || accepted.iter().any(|a| a == effort);
        if let Some(effort) = chosen {
            if accepts(effort) {
                return Ok((effort.to_owned(), true));
            }
            let name = self.name;
            ensure!(
                fallback,
                "backend {name}: unsupported effort \"{effort}\" (allowed: {})",
                accepted.join(", ")
            );
        }
        match self.kind {
            Kind::Exec(spec) if !spec.default_effort.is_empty() => Ok((spec.default_effort.clone(), true)),
            _ if accepts(role) => Ok((role.to_owned(), false)),
            _ => Ok((String::new(), false)),
        }
    }

    /// Whether it says what it does while it works. If not, its silence means nothing.
    pub(crate) fn reports(&self) -> bool {
        match self.kind {
            Kind::Claude(_) => true,
            Kind::Exec(spec) => {
                spec.transport == Some(Transport::Acp)
                    || spec.response.format == crate::Format::Text
                    || crate::progress::progress(spec).is_some()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Role, presets};
    use serde_json::{Value, json};

    fn registry(specs: Value) -> Result<Registry> {
        Registry::new(serde_json::from_value(specs).unwrap())
    }

    #[test]
    fn resolves_with_fallbacks() {
        let registry = registry(json!({
            "a": {"command": "a", "fallback": ["b", "claude"]},
            "b": {"command": "b", "fallback": ["a"]},
        }))
        .unwrap();
        let names = |name| registry.resolve(name).unwrap().iter().map(|b| b.name).collect::<Vec<_>>();
        assert_eq!(names("a"), ["a", "b", "claude"]);
        assert_eq!(names("claude"), ["claude"]);
        assert_eq!(registry.names().collect::<Vec<_>>(), ["claude", "a", "b"]);
        let error = registry.resolve("nope").unwrap_err().to_string();
        assert_eq!(error, "unknown backend \"nope\" (available: claude, a, b)");
    }

    #[test]
    fn rejects_wrong_backends() {
        for (specs, message) in [
            (json!({"a": {"command": "a", "fallback": ["z"]}}), "backend a: unknown fallback \"z\""),
            (json!({"a": {}}), "backend a: command is required"),
            (json!({"claude": {"command": "a"}}), "\"claude\" is built in"),
            (json!({"Bad Name": {"command": "a"}}), "backend name \"Bad Name\""),
        ] {
            let error = format!("{:#}", registry(specs).unwrap_err());
            assert!(error.starts_with(message), "{error}");
        }
        let presets = presets().into_iter().map(|(name, spec)| (name.to_owned(), spec)).collect();
        Registry::new(presets).unwrap();
    }

    #[test]
    fn names() {
        for name in ["my-cli_2", "9", &"a".repeat(31)] {
            validate_name(name).unwrap();
        }
        for name in ["", "claude", "-a", "_a", "A", "ñ", "a b", &"a".repeat(32)] {
            assert!(validate_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn infos() {
        let registry = registry(json!({
            "oc": {
                "command": "oc",
                "args": ["--model", "{model}", "--effort", "{effort}"],
                "model": "x/def",
                "models": {"opus": "x/o", "sonnet": "x/def", "fast": "x/f"},
            },
            "own": {"command": "p", "args": ["{effort}"], "efforts": ["fast", "deep"], "default_effort": "fast"},
            "plain": {"command": "p", "args": ["{model}"]},
        }))
        .unwrap();
        let infos = registry.infos();
        assert_eq!(infos[0].models, ["opus", "sonnet", "haiku"]);
        assert_eq!((infos[0].efforts.len(), &infos[0].default_model), (5, &None));
        assert_eq!(infos[1].models, ["x/def", "fast", "opus", "sonnet"]);
        assert_eq!((infos[1].efforts.len(), infos[1].default_model.as_deref()), (5, Some("x/def")));
        assert_eq!(infos[2].efforts, ["fast", "deep"]);
        assert_eq!(infos[2].default_effort.as_deref(), Some("fast"));
        assert!(infos[3].models.is_empty() && infos[3].efforts.is_empty());
    }

    #[test]
    fn models() {
        let registry = registry(json!({
            "x": {"command": "x", "model": "def", "models": {"opus": "x/opus", "def": "x/def"}},
            "y": {"command": "y"},
        }))
        .unwrap();
        let mut request = Request::new(Role::find("review").unwrap(), "", "/");
        let mut model = |name, chosen: Option<&str>, fallback| {
            request.model = chosen.map(str::to_owned);
            registry.get(name).unwrap().model(&request, fallback)
        };
        assert_eq!(model("claude", None, false), "sonnet");
        assert_eq!(model("claude", Some("custom"), false), "custom");
        assert_eq!(model("x", None, false), "x/def");
        assert_eq!(model("x", Some("opus"), false), "x/opus");
        assert_eq!(model("x", Some("custom"), false), "custom");
        assert_eq!(model("y", None, false), "", "the models of roles are only for claude");
        // The model was chosen for another backend.
        assert_eq!(model("claude", Some("custom"), true), "sonnet");
        assert_eq!(model("claude", Some("claude-opus-5-6"), true), "claude-opus-5-6");
        assert_eq!(model("x", Some("custom"), true), "x/def");
        assert_eq!(model("x", Some("opus"), true), "x/opus");
        assert_eq!(model("y", Some("custom"), true), "");
    }

    #[test]
    fn checks_a_choice() {
        let registry = registry(json!({
            "own": {"command": "x", "args": ["{effort}"], "efforts": ["fast", "deep"]},
            "any": {"command": "x"},
        }))
        .unwrap();
        let check = |name, effort| registry.check(name, effort).map_err(|e| e.to_string());
        for (name, effort) in
            [("claude", None), ("claude", Some("max")), ("own", Some("deep")), ("any", Some("x"))]
        {
            assert_eq!(check(name, effort), Ok(()));
        }
        assert!(check("nope", None).unwrap_err().contains("unknown backend"));
        let error = check("own", Some("high")).unwrap_err();
        assert_eq!(error, "backend own: unsupported effort \"high\" (allowed: fast, deep)");
        assert!(check("claude", Some("deep")).unwrap_err().contains("allowed: low, medium"));
    }

    #[test]
    fn efforts() {
        let registry = registry(json!({
            "own": {"command": "x", "args": ["{effort}"], "efforts": ["fast", "deep"], "default_effort": "fast"},
            "any": {"command": "x", "args": ["{effort}"]},
            "few": {"command": "x", "args": ["{effort}"], "efforts": ["fast"]},
        }))
        .unwrap();
        let mut request = Request::new(Role::find("review").unwrap(), "", "/");
        let mut effort = |name, chosen: Option<&str>, fallback| {
            request.effort = chosen.map(str::to_owned);
            registry.get(name).unwrap().effort(&request, fallback).map_err(|e| e.to_string())
        };
        let ok = |effort: &str, chosen| Ok((effort.to_owned(), chosen));
        assert_eq!(effort("own", None, false), ok("fast", true));
        assert_eq!(effort("own", Some("deep"), false), ok("deep", true));
        assert_eq!(
            effort("own", Some("high"), false).unwrap_err(),
            "backend own: unsupported effort \"high\" (allowed: fast, deep)"
        );
        assert_eq!(effort("own", Some("high"), true), ok("fast", true));
        assert_eq!(effort("any", None, false), ok("high", false));
        assert_eq!(effort("any", Some("x"), false), ok("x", true));
        assert_eq!(effort("few", None, false), ok("", false), "the role's effort is not one of its own");
        assert_eq!(effort("claude", None, false), ok("high", false));
        assert_eq!(effort("claude", Some("deep"), true), ok("high", false));
    }
}
