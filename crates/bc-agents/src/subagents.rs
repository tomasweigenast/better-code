//! Agents do their work themselves: the tools that we know are told not to
//! start others, which nobody would see.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::process::{Framing, Message, Process, Received};
use crate::spec::ExecSpec;

/// The features of Codex that start agents.
const CODEX: [&str; 2] = ["multi_agent", "multi_agent_v2"];
/// It answers in a tenth of a second.
const ASK_TIME: Duration = Duration::from_secs(5);
/// Settings that opencode adds to the ones in its files. For version 1.
const OPENCODE: (&str, &str) = ("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"task":"deny"}}"#);

/// What an answer of Codex depends on: the command, where it runs and `PATH`.
type Asked = (String, PathBuf, Option<String>);

/// What Codex said, while this process runs.
static KNOWN: Mutex<BTreeMap<Asked, Vec<String>>> = Mutex::new(BTreeMap::new());

fn is(spec: &ExecSpec, tool: &str) -> bool {
    Path::new(&spec.command).file_stem().is_some_and(|name| name == tool)
}

/// Adds the variable of opencode, unless the user has their own.
pub(crate) fn set_env(spec: &ExecSpec, env: &mut BTreeMap<String, String>) {
    if is(spec, "opencode") {
        let (name, value) = OPENCODE;
        env.entry(name.into()).or_insert_with(|| value.into());
    }
}

/// Adds the arguments of `codex exec`, unless the user's say something about it.
pub(crate) fn add_args(
    spec: &ExecSpec,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    grace: Duration,
    args: &mut Vec<String>,
) {
    let ours = is(spec, "codex") && args.first().is_some_and(|arg| arg == "exec");
    if !ours || spec.args.iter().any(|arg| arg.contains(CODEX[0])) {
        return;
    }
    let key = (spec.command.clone(), cwd.to_owned(), env.get("PATH").cloned());
    let known = KNOWN.lock().get(&key).cloned();
    let features = known.or_else(|| {
        let features = codex_features(&spec.command, env, cwd, grace)?;
        KNOWN.lock().insert(key, features.clone());
        Some(features)
    });
    let disable = features.into_iter().flatten().flat_map(|feature| ["--disable".to_owned(), feature]);
    args.splice(1..1, disable);
}

/// The ones that are on. Codex refuses to run if it is told to disable one that
/// it does not have. `None` if it does not say.
fn codex_features(
    program: &str,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    grace: Duration,
) -> Option<Vec<String>> {
    let mut command = Command::new(program);
    command.args(["features", "list"]).current_dir(cwd).env_clear().envs(env);
    let mut process = Process::spawn(&mut command, Framing::Lines, grace).ok()?;
    process.close_stdin();
    let until = Instant::now() + ASK_TIME;
    let mut features = vec![];
    loop {
        match process.recv(Some(until)) {
            Received::Message(Message::Stdout(line)) => features.extend(enabled(&line)),
            Received::Message(_) => {}
            Received::Ended => break,
            Received::Nothing => return None,
        }
    }
    process.end().ok()?.success().then_some(features)
}

/// Reads a line such as `multi_agent   stable   true`.
fn enabled(line: &[u8]) -> Option<String> {
    let line = String::from_utf8_lossy(line);
    let mut words = line.split_whitespace();
    let name = words.next().filter(|name| CODEX.contains(name))?;
    (words.next_back() == Some("true")).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::enabled;

    #[test]
    fn only_what_starts_agents_and_is_on() {
        let on = |line: &str| enabled(line.as_bytes());
        assert_eq!(on("multi_agent       deprecated         true").as_deref(), Some("multi_agent"));
        assert_eq!(on("multi_agent_v2    under development  true").as_deref(), Some("multi_agent_v2"));
        for line in
            ["multi_agent_v2  stable  false", "multi_agent_mode  removed  true", "apps  stable  true", ""]
        {
            assert_eq!(on(line), None, "{line}");
        }
    }
}
