//! Claude Code without a terminal, `claude -p`.

use std::collections::HashMap;
use std::time::Duration;

use bc_proto::{Tokens, Usage, Usd, What};
use serde_json::{Value, json};

use crate::background::Tracker;
use crate::process::{Framing, LINE_MAX, Message};
use crate::run::{Attempt, Hooked, Request, Run, RunError};
use crate::tail::Tail;
use crate::transcript::{cut, json, text, tool};

pub(crate) const MODELS: [&str; 3] = ["opus", "sonnet", "haiku"];
pub(crate) const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The tools that change something, which the hook of an agent sees before they run.
pub const HOOKED_TOOLS: [&str; 5] = ["Edit", "Write", "MultiEdit", "NotebookEdit", "Bash"];

/// It must not start agents of its own. Nobody would answer its questions: it
/// asks with `bcode ask`.
const REFUSED: &str = "Agent,Task,Workflow,AskUserQuestion";
/// Of no use to an agent that ends when it answers, and each one is text that it reads.
const USELESS: &str = "ScheduleWakeup,ListAgents,ReportFindings";
/// All that an agent that only reads has. `bcode note` and `bcode result` need Bash.
const READING: &str = "Read,Grep,Glob,Bash";

/// The brief goes to stdin.
fn args(attempt: &Attempt) -> Vec<String> {
    let request = attempt.request;
    let role = &request.role;
    let mut args = vec!["-p".to_owned()];
    let mut add = |option: &str, value: &str| {
        if !value.is_empty() {
            args.extend([option.to_owned(), value.to_owned()]);
        }
    };
    for dir in &request.add_dirs {
        add("--add-dir", &dir.to_string_lossy());
    }
    // Shows what it does while it works. With -p it needs --verbose.
    add("--output-format", "stream-json");
    add("--append-system-prompt", &attempt.system);
    if role.edits {
        add("--disallowedTools", &format!("{REFUSED},{USELESS}"));
    } else {
        add("--tools", READING);
        add("--disallowedTools", REFUSED);
    }
    add("--model", &attempt.model);
    add("--effort", &attempt.effort);
    add("--allowedTools", &allowed(request).join(","));
    // Never the mode that the user has for themselves: with "auto", an agent
    // that only reads could do anything. What is not allowed is denied.
    add("--permission-mode", if role.edits { "acceptEdits" } else { "default" });
    let mut settings = request.claude_settings.clone();
    // Nothing about tools in the user's history.
    settings.insert("attribution".into(), json!({"commit": "", "pr": "", "sessionUrl": false}));
    if !role.edits {
        // It gets the memory of better-code. And it ends soon: writing to the
        // cache for an hour costs more than what it saves.
        settings.insert("autoMemoryEnabled".into(), false.into());
        settings.insert("promptCacheTtl".into(), "5m".into());
    }
    add("--settings", &Value::Object(settings).to_string());
    args.extend(["--verbose".into(), "--no-session-persistence".into()]);
    if !role.edits {
        // The MCP servers and the skills of the user are for the agents that do work.
        args.extend(["--strict-mcp-config".into(), "--disable-slash-commands".into()]);
    }
    args
}

/// The tools of the role. What it may read with git where it works, it may also
/// read in the other folders: `cd` before git, or `-C`, would be denied.
fn allowed(request: &Request) -> Vec<String> {
    let role = &request.role;
    let mut allowed = role.allowed.clone();
    if role.runs_commands() {
        return allowed;
    }
    for dir in [&request.cwd].into_iter().chain(&request.add_dirs) {
        let dir = dir.to_string_lossy();
        // They mean something in a rule, or in a shell.
        if dir.contains(|c: char| "(),*:\"'\\$`".contains(c) || c.is_control()) {
            continue;
        }
        let dir = if dir.contains(' ') { format!("\"{dir}\"") } else { dir.into_owned() };
        for command in ["diff", "status", "log", "show", "ls-files"] {
            if role.allowed.contains(&format!("Bash(git {command}:*)")) {
                allowed.push(format!("Bash(git -C {dir} {command}:*)"));
            }
        }
    }
    allowed
}

/// Notices that Claude Code does not run the hook, which it may stop doing with
/// `-p`: nothing would keep the agent in its folders.
struct HookWatch<'a> {
    hooked: Option<&'a Hooked>,
    /// Uses of [`HOOKED_TOOLS`] without a result, with the name of the tool.
    pending: HashMap<String, String>,
}

impl HookWatch<'_> {
    /// The tool that was used without the hook, if this is its result. Only one
    /// that worked: Claude Code refuses a wrong use before it runs the hook.
    fn unseen(&mut self, what: &What) -> Option<String> {
        let hooked = self.hooked?;
        match what {
            What::Tool { id, name, .. } if HOOKED_TOOLS.contains(&name.as_str()) => {
                self.pending.insert(id.clone(), name.clone());
                None
            }
            What::ToolResult { id, error, .. } => {
                let tool = self.pending.remove(id)?;
                (!error && !hooked()).then_some(tool)
            }
            _ => None,
        }
    }
}

pub(crate) fn run(command: &[String], run: &mut Run) -> Result<String, RunError> {
    let (program, first) = command.split_first().ok_or_else(|| run.failed("no command", ""))?;
    let args = [first, &args(run.attempt)].concat();
    let mut process = run.spawn(program, &args, run.attempt.env(None), Framing::Lines)?;
    process.write(run.attempt.input.clone().into_bytes());
    process.close_stdin();
    let mut stream = Stream::default();
    let mut stderr = Tail::new(8 << 10);
    let mut tracker = Tracker::default();
    let mut hook = HookWatch { hooked: run.attempt.request.hooked.as_ref(), pending: HashMap::new() };
    while let Some(message) = run.next(&mut process)? {
        match message {
            Message::Stdout(line) => {
                let mut unseen = None;
                let event = json(&line);
                let mut background = event.as_ref().and_then(|event| tracker.saw(event));
                for what in stream.line(&line) {
                    unseen = unseen.or(hook.unseen(&what));
                    background = tracker.result(&what).or(background);
                    run.emit(what);
                }
                for (id, limit) in event.iter().flat_map(timeouts) {
                    run.watch.allow(id, limit);
                }
                if let Some(background) = background {
                    run.background(background);
                }
                if let Some(tool) = unseen {
                    return Err(RunError::Failed(format!(
                        "it was stopped because Claude Code did not run the hook of better-code before {tool}, \
                         and without it nothing keeps the agent in its folders. What it changed is still there"
                    )));
                }
            }
            Message::Stderr(bytes) => {
                stderr.push(&bytes);
                run.output(&bytes);
            }
            Message::Skipped => run.skipped(),
            Message::Decision { .. } => {}
        }
    }
    let status = process.end().map_err(|e| run.failed(&e.to_string(), ""))?;
    let stderr = stderr.text();
    // Also when it failed: the cost of a run that ended with an error is real.
    if let Some(usage) = stream.spent.take() {
        run.usage(usage);
    }
    std::mem::take(&mut stream.denied).into_iter().for_each(|what| run.denied(what));
    let (answer, error) = stream.finish();
    if !status.success() {
        let detail = if stderr.is_empty() { &answer } else { &stderr };
        let detail = if detail.is_empty() { "it did not say why" } else { detail };
        return Err(run.failed(&format!("{status}: {detail}"), &answer));
    }
    if error {
        return Err(run.failed(&format!("the run ended with an error: {answer}"), ""));
    }
    if answer.is_empty() {
        return Err(run.failed(format!("it ended without an answer. {stderr}").trim_end(), ""));
    }
    Ok(answer)
}

/// The commands of an event that say how long they may take, by their call.
fn timeouts(event: &Value) -> impl Iterator<Item = (&str, Duration)> {
    let blocks = event.pointer("/message/content").and_then(Value::as_array).into_iter().flatten();
    blocks.filter_map(|block| {
        let limit = block.pointer("/input/timeout")?.as_u64()?;
        (text(block, "/name") == "Bash").then(|| (text(block, "/id"), Duration::from_millis(limit)))
    })
}

/// Reads `--output-format stream-json`.
struct Stream {
    result: Option<(String, bool)>,
    /// What the result says the run used.
    spent: Option<Usage>,
    /// What the user's rules did not let it do.
    denied: Vec<String>,
    /// What is not JSON. Without a result, it is the answer.
    plain: Tail,
}

impl Default for Stream {
    fn default() -> Self {
        Self { result: None, spent: None, denied: vec![], plain: Tail::new(LINE_MAX) }
    }
}

impl Stream {
    fn line(&mut self, line: &[u8]) -> Vec<What> {
        let Some(event) = json(line).filter(|event| !text(event, "/type").is_empty()) else {
            self.plain.push(line);
            self.plain.push(b"\n");
            return vec![What::Output { text: format!("{}\n", String::from_utf8_lossy(line)) }];
        };
        let blocks = event.pointer("/message/content").and_then(Value::as_array).into_iter().flatten();
        match text(&event, "/type") {
            "assistant" => blocks
                .filter_map(|block| match text(block, "/type") {
                    "text" => match text(block, "/text").trim() {
                        "" => None,
                        text => Some(What::Text { text: text.into() }),
                    },
                    "tool_use" => Some(tool(text(block, "/id"), text(block, "/name"), &block["input"])),
                    _ => None,
                })
                .collect(),
            "user" => blocks
                .filter(|block| text(block, "/type") == "tool_result")
                .map(|block| What::ToolResult {
                    id: text(block, "/tool_use_id").into(),
                    output: cut(&flatten(&block["content"])),
                    error: block["is_error"] == true,
                })
                .collect(),
            "result" => {
                // Without a text there is at least the kind of error.
                let error = event["is_error"] == true;
                let pointer =
                    if error && text(&event, "/result").is_empty() { "/subtype" } else { "/result" };
                self.result = Some((text(&event, pointer).trim().into(), error));
                self.spent = Some(spent(&event));
                let denials = event["permission_denials"].as_array().into_iter().flatten();
                self.denied = denials
                    .filter_map(|denial| match tool("", text(denial, "/tool_name"), &denial["tool_input"]) {
                        What::Tool { name, summary, .. } => Some(format!("{name}: {summary}")),
                        _ => None,
                    })
                    .collect();
                vec![]
            }
            _ => vec![],
        }
    }

    /// The answer, and whether it is an error.
    fn finish(self) -> (String, bool) {
        self.result.unwrap_or_else(|| (self.plain.text(), false))
    }
}

/// What the result of a run says it used: the cost, and the tokens if it has them.
pub(crate) fn spent(result: &Value) -> Usage {
    let count = |key: &str| result["usage"][key].as_u64().unwrap_or_default();
    let tokens = result["usage"].is_object().then(|| Tokens {
        input: count("input_tokens"),
        output: count("output_tokens"),
        cache_read: count("cache_read_input_tokens"),
        cache_write: count("cache_creation_input_tokens"),
    });
    Usage { cost: result["total_cost_usd"].as_f64().and_then(Usd::from_dollars), tokens, unknown: 0 }
}

/// The content of a tool result: a string or a list of blocks.
fn flatten(content: &Value) -> String {
    match content {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            let parts =
                blocks.iter().filter_map(|block| match (text(block, "/text"), text(block, "/type")) {
                    ("", "") => None,
                    ("", kind) => Some(format!("[{kind}]")),
                    (text, _) => Some(text.to_owned()),
                });
            parts.collect::<Vec<_>>().join("\n")
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Prompts, Registry, Request, Role};

    fn read(lines: &[&str]) -> (Vec<What>, String, bool) {
        let mut stream = Stream::default();
        let entries = lines.iter().flat_map(|line| stream.line(line.as_bytes())).collect();
        let (answer, error) = stream.finish();
        (entries, answer, error)
    }

    fn args_of(request: &Request) -> Vec<String> {
        let registry = Registry::default();
        let backend = &registry.resolve("claude").unwrap()[0];
        args(&Attempt::new(&Prompts::default(), request, backend, &request.brief, false).unwrap())
    }

    fn value<'a>(args: &'a [String], option: &str) -> Option<&'a str> {
        args.iter().position(|arg| arg == option).map(|i| args[i + 1].as_str())
    }

    #[test]
    fn arguments() {
        let mut request = Request::new(Role::find("tests").unwrap(), "B", "/");
        request.effort = Some("high".into());
        let args = args_of(&request);
        assert_eq!(args[..3], ["-p", "--output-format", "stream-json"]);
        assert_eq!(value(&args, "--model"), Some("sonnet"));
        assert_eq!(value(&args, "--effort"), Some("high"));
        assert_eq!(value(&args, "--permission-mode"), Some("acceptEdits"));
        assert!(value(&args, "--allowedTools").unwrap().starts_with("Edit,Write,Bash,Read,"));
        assert!(value(&args, "--append-system-prompt").unwrap().starts_with("You are a test engineer."));
        assert!(args.contains(&"--verbose".into()) && args.contains(&"--no-session-persistence".into()));
        assert!(!args.contains(&"B".into()), "the brief goes to stdin");

        request.role = Role::find("review").unwrap();
        let args = args_of(&request);
        assert_eq!(value(&args, "--permission-mode"), Some("default"));
        assert!(value(&args, "--allowedTools").unwrap().contains("Bash(bcode criterion:*)"));
    }

    fn settings_of(args: &[String]) -> Value {
        serde_json::from_str(value(args, "--settings").unwrap()).unwrap()
    }

    #[test]
    fn who_reads_gets_only_what_it_needs() {
        for role in Role::all().into_iter().filter(|role| !role.edits) {
            let mut request = Request::new(role, "B", "/");
            request.claude_settings.insert("hooks".into(), json!({"Stop": []}));
            let (name, args) = (&request.role.name, args_of(&request));
            assert_eq!(value(&args, "--tools"), Some("Read,Grep,Glob,Bash"), "{name}");
            assert_eq!(value(&args, "--disallowedTools"), Some("Agent,Task,Workflow,AskUserQuestion"));
            for option in ["--strict-mcp-config", "--disable-slash-commands"] {
                assert!(args.contains(&option.to_owned()), "{name}: {option}");
            }
            let settings = settings_of(&args);
            assert_eq!(settings["autoMemoryEnabled"], false, "{name}");
            assert_eq!(settings["promptCacheTtl"], "5m", "{name}");
            assert_eq!(settings["hooks"], json!({"Stop": []}), "{name}");
            let has = |tool: &String| READING.split(',').any(|has| tool.split('(').next() == Some(has));
            assert!(request.role.allowed.iter().all(has), "{name} is allowed a tool that it does not have");
        }
    }

    #[test]
    fn who_edits_keeps_what_the_user_has() {
        for role in Role::all().into_iter().filter(|role| role.edits) {
            let request = Request::new(role, "B", "/");
            let (name, args) = (&request.role.name, args_of(&request));
            let refused = "Agent,Task,Workflow,AskUserQuestion,ScheduleWakeup,ListAgents,ReportFindings";
            assert_eq!(value(&args, "--disallowedTools"), Some(refused), "{name}");
            for option in ["--tools", "--strict-mcp-config", "--disable-slash-commands"] {
                assert!(!args.contains(&option.to_owned()), "{name}: {option}");
            }
            let settings = settings_of(&args);
            assert_eq!(
                (&settings["autoMemoryEnabled"], &settings["promptCacheTtl"]),
                (&Value::Null, &Value::Null)
            );
        }
    }

    #[test]
    fn reads_with_git_in_every_folder() {
        let mut request = Request::new(Role::find("review").unwrap(), "B", "/api");
        request.add_dirs = vec!["/my docs".into(), "/a,Bash(rm:*)".into(), "/$(id)".into()];
        let allowed = allowed(&request);
        let of_git: Vec<_> = allowed.iter().filter(|tool| tool.contains(" -C ")).collect();
        assert_eq!(of_git.len(), 10, "{of_git:?}");
        assert_eq!(of_git[0], "Bash(git -C /api diff:*)");
        assert_eq!(of_git[4], "Bash(git -C /api ls-files:*)");
        assert_eq!(of_git[6], "Bash(git -C \"/my docs\" status:*)");
        // Only to read.
        request.role = Role::find("merge").unwrap();
        assert!(!super::allowed(&request).iter().any(|tool| tool.contains(" -C ") && tool.contains("add")));
        request.role = Role::find("tests").unwrap();
        assert_eq!(super::allowed(&request), request.role.allowed);
    }

    #[test]
    fn directories_and_settings() {
        let mut request = Request::new(Role { edits: true, ..Role::default() }, "B", "/");
        request.add_dirs = vec!["/web".into(), "/my docs".into()];
        request.claude_settings.insert("hooks".into(), json!({"Stop": []}));
        request.claude_settings.insert("attribution".into(), "x".into());
        let args = args_of(&request);
        assert_eq!(args[1..5], ["--add-dir", "/web", "--add-dir", "/my docs"]);
        assert_eq!(
            settings_of(&args),
            json!({"hooks": {"Stop": []}, "attribution": {"commit": "", "pr": "", "sessionUrl": false}})
        );
        assert_eq!(value(&args, "--append-system-prompt"), None, "a role without a prompt");
    }

    #[test]
    fn stream() {
        let (entries, answer, error) = read(&[
            r#"{"type":"system","subtype":"init"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":" looking\n"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls   -la"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}],"is_error":true}]}}"#,
            r#"{"type":"user","message":{"content":"a string"}}"#,
            r#"{"type":"result","subtype":"success","result":"done","is_error":false}"#,
        ]);
        assert_eq!((answer.as_str(), error), ("done", false));
        assert_eq!(
            entries,
            [
                What::Text { text: "looking".into() },
                What::Tool {
                    id: "t1".into(),
                    name: "Bash".into(),
                    summary: "ls -la".into(),
                    input: "ls   -la".into()
                },
                What::ToolResult { id: "t1".into(), output: "a\n[image]\nb".into(), error: true },
            ]
        );
    }

    #[test]
    fn output_that_is_not_json() {
        let (entries, answer, _) = read(&["plain", r#"{"no":"type"}"#, "text"]);
        assert_eq!(answer, "plain\n{\"no\":\"type\"}\ntext");
        assert_eq!(entries[0], What::Output { text: "plain\n".into() });
        let (_, answer, _) = read(&["warning", r#"{"type":"result","result":"x"}"#]);
        assert_eq!(answer, "x");
    }

    #[test]
    fn errors() {
        assert_eq!(
            read(&[r#"{"type":"result","result":"no credit","is_error":true}"#]).1,
            "no credit".to_owned()
        );
        let (_, answer, error) = read(&[r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#]);
        assert_eq!((answer.as_str(), error), ("error_max_turns", true));
    }

    #[test]
    fn denials() {
        let mut stream = Stream::default();
        let result = json!({"type": "result", "result": "done", "permission_denials": [
            {"tool_name": "Bash", "tool_use_id": "t1", "tool_input": {"command": "make   all"}}
        ]});
        stream.line(result.to_string().as_bytes());
        assert_eq!(stream.denied, ["Bash: make all"]);
        assert_eq!(stream.finish(), ("done".into(), false));
    }

    #[test]
    fn invalid_utf8() {
        let mut stream = Stream::default();
        stream.line(b"{\"type\":\"result\",\"result\":\"a\xff\"}");
        assert_eq!(stream.finish().0, "a\u{fffd}");
    }
}
