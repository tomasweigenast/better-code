//! Command line tools that get a prompt and print the answer.

use bc_proto::{Tokens, Usage, What};
use serde_json::Value;

use crate::process::{Framing, Message};
use crate::progress::progress;
use crate::response::Response;
use crate::run::{Request, Run, RunError};
use crate::spec::{ExecSpec, Format, Input};
use crate::subagents;
use crate::tail::Tail;
use crate::transcript::{json, tail};

/// What a turn says it used, in tokens: no cost. Codex says it at the end of each turn.
fn turn_usage(line: &Value) -> Option<Usage> {
    if line["type"] != "turn.completed" {
        return None;
    }
    let usage = line.get("usage")?;
    let count = |key: &str| usage[key].as_u64().unwrap_or_default();
    let tokens = Tokens {
        input: count("input_tokens"),
        output: count("output_tokens"),
        cache_read: count("cached_input_tokens"),
        cache_write: 0,
    };
    Some(Usage { cost: None, tokens: Some(tokens), unknown: 0 })
}

pub(crate) fn run(spec: &ExecSpec, run: &mut Run) -> Result<String, RunError> {
    let format = spec.response.format;
    let framing = if format == Format::Jsonl { Framing::Lines } else { Framing::Text };
    let attempt = run.attempt;
    let (mut args, env) = (attempt.exec_args(spec), attempt.env(Some(spec)));
    let Request { role, kill_grace, .. } = attempt.request;
    subagents::add_args(spec, role.edits, &env, &attempt.cwd, *kill_grace, &mut args);
    let mut process = run.spawn(&spec.command, &args, env, framing)?;
    if spec.input != Some(Input::Argument) {
        process.write(attempt.prompt().into_bytes());
    }
    process.close_stdin();

    let mut progress = progress(spec);
    let mut response = Response::new(&spec.response);
    let mut stderr = Tail::new(8 << 10);
    let mut last_text = String::new();
    while let Some(message) = run.next(&mut process)? {
        match message {
            Message::Stdout(line) if format == Format::Jsonl => match json(&line) {
                Some(value) => {
                    response.line(&value);
                    if let Some(usage) = turn_usage(&value) {
                        run.usage(usage);
                    }
                    match &mut progress {
                        Some(progress) => {
                            for what in progress.line(&value) {
                                if let What::Text { text } = &what {
                                    last_text.clone_from(text);
                                }
                                run.emit(what);
                            }
                        }
                        None => response.push(&[&line, &b"\n"[..]].concat()),
                    }
                }
                // Not what it should print: probably an error.
                None => stderr.push(&[&line, &b"\n"[..]].concat()),
            },
            Message::Stdout(text) => {
                response.push(&text);
                if format == Format::Text {
                    run.output(&text);
                }
            }
            Message::Stderr(text) => {
                stderr.push(&text);
                if !progress.as_ref().is_some_and(|progress| progress.quiet_stderr()) {
                    run.output(&text);
                }
            }
            Message::Skipped => run.skipped(),
            Message::Decision { .. } => {}
        }
    }

    let status = process.end().map_err(|e| run.failed(&e.to_string(), ""))?;
    let failure = progress.as_ref().and_then(|progress| progress.failure());
    let raw = if progress.is_some() { last_text.clone() } else { response.raw() };
    let answer = if status.success() && failure.is_none() { response.answer() } else { Err(String::new()) };
    let answer = answer.map_err(|wrong| {
        let status = if status.success() { String::new() } else { status.to_string() };
        let mut details = vec![status, failure.unwrap_or_default().to_owned(), wrong, stderr.text()];
        if details[1..].iter().all(String::is_empty) {
            details.push(tail(&raw, 500).to_owned());
        }
        details.retain(|detail| !detail.is_empty());
        run.failed(&details.join(": "), &raw)
    })?;
    if format != Format::Text && answer != last_text {
        run.emit(What::Text { text: answer.clone() });
    }
    Ok(answer)
}
