//! Backends described by data: any command line tool that takes a prompt.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// A command line tool that runs an agent.
///
/// `args` may contain `{model}`, `{effort}`, `{dir}` (where it works) and
/// `{prompt}`. An argument that ends up empty is dropped together with the
/// option before it, so `["--model", "{model}"]` disappears without a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecSpec {
    pub command: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Added if the role may edit files.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub edit_args: Vec<String>,
    /// Added if the role may run any command.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run_args: Vec<String>,
    /// Added for each other directory that the agent may use, its `{dir}`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub add_dir_args: Vec<String>,
    /// How the tool is spoken to. Without one, it gets a prompt and its output
    /// is the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp_policy: Option<AcpPolicy>,
    /// Commands that the tests agent runs without asking, exactly as written.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acp_allow_commands: Vec<String>,
    /// Where the prompt goes. Defaults to stdin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    /// Used when the request has none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// Other names for its models, e.g. opus → anthropic/claude-opus-5-6.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, String>,
    /// Those it accepts; any if empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub default_effort: String,
    /// The longest it may run, e.g. 1h30m.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub timeout: String,
    /// Used instead of the one of the request.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub idle_timeout: String,
    #[serde(skip_serializing_if = "EnvSpec::is_empty")]
    pub env: EnvSpec,
    #[serde(skip_serializing_if = "ResponseSpec::is_empty")]
    pub response: ResponseSpec,
    /// Backends that take over if this one fails, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fallback: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    /// Agent Client Protocol: JSON-RPC over stdin and stdout.
    Acp,
}

/// Who decides when an ACP agent asks for permission.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpPolicy {
    /// Tests may be edited and the listed commands run; the user decides the rest.
    #[default]
    Auto,
    /// The user decides everything.
    Manual,
    /// Like auto, but the rest is denied.
    Strict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Stdin,
    /// In `{prompt}`.
    Argument,
}

/// The environment of the tool.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvSpec {
    /// The only variables it gets of the user's; all if empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inherit: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
}

impl EnvSpec {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Where the answer is in the output.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ResponseSpec {
    pub format: Format,
    /// JSON pointer to its text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pointer: String,
    /// Only for jsonl: values that a line must have, by JSON pointer.
    #[serde(rename = "match", skip_serializing_if = "BTreeMap::is_empty")]
    pub matching: BTreeMap<String, String>,
    /// Only for jsonl.
    pub take: Take,
}

impl ResponseSpec {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// All of it.
    #[default]
    Text,
    Json,
    Jsonl,
}

/// Which of the lines that match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Take {
    #[default]
    Last,
    Concat,
}

impl ExecSpec {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.command.is_empty(), "command is required");
        self.validate_transport()?;
        if self.input == Some(Input::Argument) {
            let prompts: usize = self.args.iter().map(|arg| arg.matches("{prompt}").count()).sum();
            ensure!(prompts == 1, "input argument needs exactly one {{prompt}} in args");
        }
        if self.response.format != Format::Text {
            ensure!(!self.response.pointer.is_empty(), "response.pointer is required for json and jsonl");
        }
        let pointers = self.response.matching.keys().chain([&self.response.pointer]);
        for pointer in pointers.filter(|p| !p.is_empty()) {
            ensure!(pointer.starts_with('/'), "response: the JSON pointer \"{pointer}\" must start with /");
        }
        self.validate_efforts()?;
        self.timeout().context("timeout")?;
        self.idle_timeout().context("idle_timeout")?;
        Ok(())
    }

    fn validate_transport(&self) -> Result<()> {
        let Some(Transport::Acp) = self.transport else {
            let acp = self.acp_policy.is_some() || !self.acp_allow_commands.is_empty();
            ensure!(!acp, "ACP permissions require transport: acp");
            return Ok(());
        };
        let ours = self.input.is_some()
            || !self.edit_args.is_empty()
            || !self.run_args.is_empty()
            || !self.response.is_empty();
        ensure!(!ours, "ACP manages input, edit permissions and output");
        for arg in &self.args {
            let incompatible = arg.contains("{prompt}")
                || arg.starts_with("--permission-mode")
                || ["-p", "--print", "--yolo", "--dangerously-skip-permissions", "--accept-edits"]
                    .contains(&arg.as_str());
            ensure!(!incompatible, "incompatible ACP argument \"{arg}\"");
        }
        ensure!(
            self.acp_allow_commands.iter().all(|c| !c.trim().is_empty()),
            "empty command in acp_allow_commands"
        );
        Ok(())
    }

    fn validate_efforts(&self) -> Result<()> {
        if self.efforts.is_empty() && self.default_effort.is_empty() {
            return Ok(());
        }
        ensure!(self.uses_effort(), "efforts and default_effort require ACP or {{effort}} in args");
        for (i, effort) in self.efforts.iter().enumerate() {
            let wrong = effort.is_empty() || effort.trim() != effort || self.efforts[..i].contains(effort);
            ensure!(!wrong, "empty, duplicate or untrimmed effort \"{effort}\"");
        }
        let default = &self.default_effort;
        ensure!(
            default.is_empty() || self.efforts.contains(default),
            "default_effort \"{default}\" must be listed in efforts"
        );
        Ok(())
    }

    /// Whether efforts mean something to it.
    pub fn uses_effort(&self) -> bool {
        self.transport == Some(Transport::Acp) || self.args.iter().any(|arg| arg.contains("{effort}"))
    }

    pub fn timeout(&self) -> Result<Option<Duration>> {
        parse_duration(&self.timeout)
    }

    pub fn idle_timeout(&self) -> Result<Option<Duration>> {
        parse_duration(&self.idle_timeout)
    }
}

/// Durations as Go writes them: 30m, 1h30m, 1.5s, 500ms. None if empty or 0,
/// which mean no limit.
fn parse_duration(text: &str) -> Result<Option<Duration>> {
    let mut rest = text;
    let mut seconds = 0.0;
    while !rest.is_empty() && rest != "0" {
        let number = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        let unit = rest[number..].find(|c: char| c.is_ascii_digit() || c == '.');
        let unit = unit.map_or(rest.len(), |end| number + end);
        let scale = match &rest[number..unit] {
            "ms" => 0.001,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => bail!("\"{text}\" is not a duration such as 30m or 1h30m"),
        };
        let value: f64 =
            rest[..number].parse().ok().with_context(|| format!("\"{text}\" is not a duration"))?;
        seconds += value * scale;
        rest = &rest[unit..];
    }
    let duration = Duration::try_from_secs_f64(seconds).with_context(|| format!("\"{text}\" is too long"))?;
    Ok(Some(duration).filter(|d| !d.is_zero()))
}

/// Ready-made backends, to start from.
pub fn presets() -> BTreeMap<&'static str, ExecSpec> {
    let strings = |args: &[&str]| args.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
    let map = |pairs: &[(&str, &str)]| pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
    BTreeMap::from([
        (
            "cmd",
            ExecSpec {
                command: "cmd".into(),
                args: strings(&[
                    "-p",
                    "--skip-onboarding",
                    "--no-session",
                    "--output-format",
                    "json",
                    "--model",
                    "{model}",
                    "--effort",
                    "{effort}",
                ]),
                edit_args: strings(&["--accept-edits"]),
                // Without it, print mode blocks shell commands.
                run_args: strings(&["--yolo"]),
                add_dir_args: strings(&["--add-dir", "{dir}"]),
                input: Some(Input::Stdin),
                timeout: "30m".into(),
                response: ResponseSpec {
                    format: Format::Jsonl,
                    pointer: "/finalText".into(),
                    matching: map(&[("/type", "result")]),
                    take: Take::Last,
                },
                ..Default::default()
            },
        ),
        (
            "cmd-acp",
            ExecSpec {
                command: "cmd".into(),
                transport: Some(Transport::Acp),
                args: strings(&["acp"]),
                model: "deepseek/deepseek-v4-flash".into(),
                acp_policy: Some(AcpPolicy::Auto),
                timeout: "30m".into(),
                ..Default::default()
            },
        ),
        (
            "codex",
            ExecSpec {
                command: "codex".into(),
                args: strings(&["exec", "--json", "--ephemeral", "-"]),
                add_dir_args: strings(&["--add-dir", "{dir}"]),
                response: ResponseSpec {
                    format: Format::Jsonl,
                    pointer: "/item/text".into(),
                    matching: map(&[("/type", "item.completed"), ("/item/type", "agent_message")]),
                    take: Take::Last,
                },
                ..Default::default()
            },
        ),
        (
            "gemini",
            ExecSpec {
                command: "gemini".into(),
                args: strings(&["--output-format", "json", "--model", "{model}"]),
                add_dir_args: strings(&["--include-directories", "{dir}"]),
                response: ResponseSpec {
                    format: Format::Json,
                    pointer: "/response".into(),
                    ..Default::default()
                },
                fallback: strings(&["claude"]),
                ..Default::default()
            },
        ),
        (
            "opencode",
            ExecSpec {
                command: "opencode".into(),
                args: strings(&["run", "--model", "{model}", "{prompt}"]),
                edit_args: strings(&["--auto"]),
                input: Some(Input::Argument),
                model: "opencode-go/deepseek-v4-pro".into(),
                timeout: "30m".into(),
                ..Default::default()
            },
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn spec(value: Value) -> ExecSpec {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn presets_are_valid_and_survive_json() {
        for (name, preset) in presets() {
            preset.validate().unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(spec(serde_json::to_value(&preset).unwrap()), preset);
        }
    }

    #[test]
    fn reads_the_files_of_the_go_version() {
        let codex = json!({
            "command": "codex",
            "args": ["exec", "--json", "--ephemeral", "-"],
            "response": {
                "format": "jsonl",
                "match": {"/type": "item.completed", "/item/type": "agent_message"},
                "pointer": "/item/text",
            },
            "env": {"inherit": ["PATH"], "values": {"A": "b"}},
        });
        let read = spec(codex.clone());
        assert_eq!(read.response, presets()["codex"].response);
        assert_eq!(read.env.inherit, ["PATH"]);
        assert!(serde_json::from_value::<ExecSpec>(json!({"command": "x", "modle": "y"})).is_err());
    }

    #[test]
    fn says_what_is_wrong() {
        for (value, message) in [
            (json!({}), "command is required"),
            (json!({"command": "x", "acp_policy": "auto"}), "ACP permissions require transport: acp"),
            (json!({"command": "x", "acp_allow_commands": ["ls"]}), "ACP permissions require transport: acp"),
            (json!({"command": "x", "transport": "acp", "run_args": ["a"]}), "ACP manages input"),
            (json!({"command": "x", "transport": "acp", "input": "stdin"}), "ACP manages input"),
            (json!({"command": "x", "transport": "acp", "args": ["--yolo"]}), "ACP argument \"--yolo\""),
            (json!({"command": "x", "transport": "acp", "args": ["--permission-mode=x"]}), "ACP argument"),
            (json!({"command": "x", "transport": "acp", "acp_allow_commands": [" "]}), "empty command"),
            (json!({"command": "x", "input": "argument"}), "exactly one {prompt}"),
            (json!({"command": "x", "input": "argument", "args": ["{prompt}{prompt}"]}), "exactly one"),
            (json!({"command": "x", "response": {"format": "json"}}), "response.pointer is required"),
            (json!({"command": "x", "response": {"format": "json", "pointer": "a"}}), "must start with /"),
            (json!({"command": "x", "efforts": ["a"]}), "require ACP or {effort}"),
            (json!({"command": "x", "args": ["{effort}"], "efforts": ["a", "a"]}), "duplicate"),
            (json!({"command": "x", "args": ["{effort}"], "efforts": ["a "]}), "untrimmed"),
            (
                json!({"command": "x", "args": ["{effort}"], "efforts": ["a"], "default_effort": "b"}),
                "\"b\" must be listed",
            ),
            (json!({"command": "x", "timeout": "soon"}), "timeout"),
            (json!({"command": "x", "idle_timeout": "5"}), "idle_timeout"),
        ] {
            let error = format!("{:#}", spec(value.clone()).validate().unwrap_err());
            assert!(error.contains(message), "{value}: {error}");
        }
        let acp = json!({"command": "x", "transport": "acp", "efforts": ["a"], "default_effort": "a"});
        spec(acp).validate().unwrap();
        for unknown in [json!({"transport": "http"}), json!({"acp_policy": "yes"}), json!({"input": "file"})]
        {
            assert!(serde_json::from_value::<ExecSpec>(unknown).is_err());
        }
    }

    #[test]
    fn durations() {
        let ms = |text| parse_duration(text).unwrap().map(|d| d.as_millis());
        assert_eq!(ms("30m"), Some(1_800_000));
        assert_eq!(ms("1h30m"), Some(5_400_000));
        assert_eq!(ms("1.5s"), Some(1500));
        assert_eq!(ms("300ms"), Some(300));
        assert_eq!((ms(""), ms("0"), ms("0s")), (None, None, None));
        for wrong in ["5", "m", "-1s", "1 h", "1d", "1.2.3s", "ñ", "99999999999999999999999h"] {
            assert!(parse_duration(wrong).is_err(), "{wrong}");
        }
    }
}
