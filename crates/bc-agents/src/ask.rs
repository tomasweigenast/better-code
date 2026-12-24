//! One question to a model, which has no tools and remembers nothing.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use bc_proto::Usage;
use serde_json::Value;

use crate::claude::spent;
use crate::process::{Framing, Message, Process, Received};
use crate::tail::Tail;

/// It chooses from a list: more than this is a mistake.
const MAX_BUDGET: &str = "0.10";
const SETTINGS: &str = r#"{"disableAllHooks":true,"promptCacheTtl":"5m"}"#;
const ANSWER_MAX: usize = 1 << 20;
const ERROR_MAX: usize = 160;

pub struct Question<'a> {
    /// How Claude Code is run.
    pub command: &'a [String],
    pub env: &'a [(String, String)],
    /// Without a project: its instructions would only cost more.
    pub cwd: &'a Path,
    pub model: &'a str,
    pub system: &'a str,
    pub text: &'a str,
    pub timeout: Duration,
}

/// What it used is known also if it failed.
#[derive(Debug)]
pub struct Asked {
    pub answer: Result<String>,
    pub usage: Usage,
}

/// Asks with Claude Code, on this thread.
pub fn ask(question: &Question) -> Asked {
    match run(question) {
        Ok(output) => read(&output),
        Err(e) => Asked { answer: Err(e), usage: Usage::default() },
    }
}

fn run(question: &Question) -> Result<Vec<u8>> {
    let Some((program, first)) = question.command.split_first() else { bail!("no command") };
    let mut command = Command::new(program);
    command.args(first).args(["-p", "--model", question.model, "--output-format", "json"]);
    command.args(["--tools", "", "--no-session-persistence", "--max-budget-usd", MAX_BUDGET]);
    // `--tools` says nothing of the MCP servers of the user, and their tools
    // are most of what the question would cost. Their hooks are not for it either.
    // Writing to the cache for an hour, as by default, costs more than an
    // answer that nobody asks again.
    command.args(["--strict-mcp-config", "--settings", SETTINGS]);
    command.args(["--system-prompt", question.system]);
    command.current_dir(question.cwd).env_clear();
    // Not one of ours: it must not pass for the session that asks.
    command.envs(question.env.iter().filter(|(name, _)| !name.starts_with("BC_")).cloned());
    let until = Instant::now() + question.timeout;
    let mut process = Process::spawn(&mut command, Framing::Text, Duration::from_millis(200))?;
    process.write(question.text.as_bytes().to_vec());
    process.close_stdin();
    let mut output = vec![];
    let mut stderr = Tail::new(4 << 10);
    loop {
        match process.recv(Some(until)) {
            Received::Message(Message::Stdout(bytes)) => output.extend(bytes),
            Received::Message(Message::Stderr(bytes)) => stderr.push(&bytes),
            Received::Message(_) => {}
            Received::Nothing => {}
            Received::Ended => break,
        }
        ensure!(output.len() <= ANSWER_MAX, "the answer is too long");
        if Instant::now() >= until {
            let _ = process.end();
            bail!("no answer in {}s", question.timeout.as_secs());
        }
    }
    let status = process.end()?;
    // With an answer, it says more than the code does.
    if !status.success() && output.iter().all(u8::is_ascii_whitespace) {
        bail!("{status}: {}", one_line(&stderr.text()));
    }
    Ok(output)
}

fn read(output: &[u8]) -> Asked {
    let Ok(event) = serde_json::from_slice::<Value>(output) else {
        let text = one_line(&String::from_utf8_lossy(output));
        return Asked { answer: Err(anyhow::anyhow!("bad answer: {text}")), usage: Usage::default() };
    };
    let text = event["result"].as_str().unwrap_or_default().trim();
    let answer = match event["is_error"] == true || text.is_empty() {
        false => Ok(text.to_owned()),
        true if text.is_empty() => Err(anyhow::anyhow!("no answer")),
        true => Err(anyhow::anyhow!("{}", one_line(text))),
    };
    Asked { answer, usage: spent(&event) }
}

fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(ERROR_MAX) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::Usd;

    use super::*;

    fn asked(script: &str, timeout: Duration) -> Asked {
        let env: Vec<_> = [("PATH", "/usr/bin:/bin"), ("BC_SESSION", "k3f9")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .into();
        let command = ["sh", "-c", script, "claude"].map(str::to_owned);
        ask(&Question {
            command: &command,
            env: &env,
            cwd: Path::new("/"),
            model: "haiku",
            system: "S",
            text: "Q",
            timeout,
        })
    }

    const TIME: Duration = Duration::from_secs(20);

    #[test]
    fn asks_without_tools_or_our_variables() {
        let script = r#"printf '{"result": "%s", "total_cost_usd": 0.5}' "$(cat)|${BC_SESSION-none}|$(echo "$*" | tr -d '"')""#;
        let asked = asked(script, TIME);
        let answer = asked.answer.unwrap();
        assert!(
            answer.starts_with("Q|none|-p --model haiku --output-format json --tools  --no-session"),
            "{answer}"
        );
        let own = "--max-budget-usd 0.10 --strict-mcp-config \
                   --settings {disableAllHooks:true,promptCacheTtl:5m} --system-prompt S";
        assert!(answer.ends_with(own), "{answer}");
        assert_eq!(asked.usage.cost, Usd::from_dollars(0.5));
    }

    #[test]
    fn a_failure_is_one_short_line_and_its_cost_counts() {
        let failed = asked(
            r#"printf '%s' '{"result": "no\ncredit", "is_error": true, "total_cost_usd": 0.1}'; exit 1"#,
            TIME,
        );
        assert_eq!(failed.answer.unwrap_err().to_string(), "no credit");
        assert_eq!(failed.usage.cost, Usd::from_dollars(0.1));
        let error = asked("echo 'a\nb' >&2; exit 3", TIME).answer.unwrap_err().to_string();
        assert!(error.ends_with(": a b"), "{error}");
        let error = asked("yes x | head -c 9000", TIME).answer.unwrap_err().to_string();
        assert!(error.starts_with("bad answer: x x") && error.chars().count() < 180, "{error}");
    }

    #[test]
    fn it_does_not_wait_for_ever() {
        let started = Instant::now();
        let error = asked("sleep 60", Duration::from_millis(100)).answer.unwrap_err().to_string();
        assert!(error.starts_with("no answer in") && started.elapsed() < TIME, "{error}");
    }
}
