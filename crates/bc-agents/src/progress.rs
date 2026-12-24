//! What some tools report while they work, in JSON lines.

use std::collections::HashMap;
use std::path::Path;

use bc_proto::What;
use serde_json::Value;

use crate::spec::{ExecSpec, Format};
use crate::transcript::{cut, summary, text, texts, tool};

pub(crate) trait Progress {
    fn line(&mut self, line: &Value) -> Vec<What>;

    /// Why the agent says that it failed.
    fn failure(&self) -> Option<&str> {
        None
    }

    /// Whether its stderr is only for diagnosing failures.
    fn quiet_stderr(&self) -> bool {
        false
    }
}

/// For the tools that we know.
pub(crate) fn progress(spec: &ExecSpec) -> Option<Box<dyn Progress>> {
    if spec.response.format != Format::Jsonl {
        return None;
    }
    match Path::new(&spec.command).file_stem()?.to_str()? {
        "cmd" => Some(Box::new(CommandCode::default())),
        "codex" => Some(Box::new(Codex::default())),
        _ => None,
    }
}

fn result(id: &str, output: &str, error: bool) -> What {
    What::ToolResult { id: id.into(), output: cut(output), error }
}

/// `codex exec --json`.
#[derive(Default)]
struct Codex {
    failure: Option<String>,
}

impl Progress for Codex {
    fn line(&mut self, line: &Value) -> Vec<What> {
        let id = text(line, "/item/id");
        let entry = match (text(line, "/type"), text(line, "/item/type")) {
            ("thread.started", _) => What::Phase { text: "Codex session started".into() },
            ("turn.started", _) => What::Phase { text: "Waiting for Codex".into() },
            ("turn.failed", _) => {
                let message = text(line, "/error/message");
                self.failure = Some(if message.is_empty() { "the turn failed" } else { message }.into());
                return vec![];
            }
            ("item.started", "command_execution") => {
                let command = text(line, "/item/command");
                What::Tool {
                    id: id.into(),
                    name: "Bash".into(),
                    summary: summary(command),
                    input: cut(command),
                }
            }
            ("item.started", "mcp_tool_call") => {
                let name = format!("{}/{}", text(line, "/item/server"), text(line, "/item/tool"));
                tool(id, &name, &line["item"]["arguments"])
            }
            ("item.completed", "agent_message") => match text(line, "/item/text").trim() {
                "" => return vec![],
                message => What::Text { text: message.into() },
            },
            ("item.completed", "command_execution" | "mcp_tool_call") => {
                let code = line.pointer("/item/exit_code").and_then(Value::as_i64);
                let failed = text(line, "/item/status") == "failed" || code.is_some_and(|code| code != 0);
                result(id, text(line, "/item/aggregated_output"), failed)
            }
            _ => return vec![],
        };
        vec![entry]
    }

    fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn quiet_stderr(&self) -> bool {
        true
    }
}

/// `cmd -p --output-format json`, Command Code.
#[derive(Default)]
struct CommandCode {
    model: String,
    /// Inputs of the calls that did not start yet.
    queued: HashMap<String, Value>,
}

impl CommandCode {
    fn tool(&mut self, id: &str, event: &Value) -> What {
        // As Claude Code calls them.
        let name = match text(event, "/toolName") {
            "shell_command" => "Bash",
            "read_file" => "Read",
            "write_file" => "Write",
            "edit_file" => "Edit",
            "grep" => "Grep",
            other => other,
        };
        tool(id, name, &self.queued.remove(id).unwrap_or_default())
    }
}

impl Progress for CommandCode {
    fn line(&mut self, line: &Value) -> Vec<What> {
        let event = &line["event"];
        if text(line, "/type") != "event" {
            return vec![];
        }
        let id = text(event, "/toolCallId");
        let entry = match text(event, "/type") {
            "model_request_start" => match text(event, "/model") {
                model if model.is_empty() || model == self.model => return vec![],
                model => {
                    self.model = model.into();
                    What::Phase { text: format!("Model: {model}") }
                }
            },
            "tool_queued" => {
                if !id.is_empty() {
                    self.queued.insert(id.into(), event["input"].clone());
                }
                return vec![];
            }
            "tool_running" => {
                let mut call = self.tool(id, event);
                let description = text(event, "/description");
                if let What::Tool { summary: short, .. } = &mut call
                    && !description.is_empty()
                    && description != text(event, "/toolName")
                {
                    *short = summary(description);
                }
                call
            }
            "tool_denied" | "tool_hook_blocked" => {
                let reasons = [text(event, "/hookOutput"), text(event, "/error"), "denied by Command Code"];
                let reason = reasons.into_iter().find(|reason| !reason.is_empty()).unwrap_or_default();
                return vec![self.tool(id, event), result(id, reason, true)];
            }
            "tool_completed" => result(id, &texts(event.get("result")).collect::<Vec<_>>().join("\n"), false),
            "tool_errored" => result(id, text(event, "/error"), true),
            "turn_end" => {
                self.queued.clear();
                return vec![];
            }
            "message_end" => {
                let parts: Vec<_> =
                    texts(event.get("content")).filter(|part| !part.trim().is_empty()).collect();
                if parts.is_empty() {
                    return vec![];
                }
                What::Text { text: parts.join("\n").trim().into() }
            }
            _ => return vec![],
        };
        vec![entry]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::json;

    fn render(mut progress: impl Progress, lines: &str) -> Vec<What> {
        lines.lines().filter_map(|line| json(line.as_bytes())).flat_map(|line| progress.line(&line)).collect()
    }

    fn call(id: &str, name: &str, summary: &str, input: &str) -> What {
        What::Tool { id: id.into(), name: name.into(), summary: summary.into(), input: input.into() }
    }

    fn phase(text: &str) -> What {
        What::Phase { text: text.into() }
    }

    #[test]
    fn command_code() {
        let lines = r#"
{"type":"event","event":{"type":"model_request_start","model":"deepseek/test"}}
{"type":"event","event":{"type":"tool_queued","toolCallId":"a","toolName":"read_file","input":{"path":"test.go"}}}
{"type":"event","event":{"type":"tool_queued","toolCallId":"b","toolName":"grep","input":{"pattern":"test"}}}
{"type":"event","event":{"type":"tool_running","toolCallId":"b","toolName":"grep","description":"grep"}}
{"type":"event","event":{"type":"tool_running","toolCallId":"a","toolName":"read_file","description":"read_file"}}
{"type":"event","event":{"type":"tool_errored","toolCallId":"b","error":"Invalid search"}}
{"type":"event","event":{"type":"tool_completed","toolCallId":"a","result":[{"type":"text","text":"package test"}]}}
{"type":"event","event":{"type":"model_request_start","model":"deepseek/test"}}
{"type":"event","event":{"type":"model_request_start","model":"fallback/test"}}
{"type":"event","event":{"type":"tool_running","toolName":"read_file","description":"Reading other.go"}}
{"type":"event","event":{"type":"tool_queued","toolCallId":"c","toolName":"shell_command","input":{"command":"go test ./..."}}}
{"type":"event","event":{"type":"tool_hook_blocked","toolCallId":"c","toolName":"shell_command","hookOutput":"needs --yolo"}}
{"type":"event","event":{"type":"tool_denied","toolCallId":"d","toolName":"write_file"}}
{"type":"event","event":{"type":"message_end","content":[{"type":"text","text":" "}]}}
{"type":"event","event":{"type":"message_end","content":[{"type":"text","text":"Final answer"}]}}
{"type":"result","subtype":"success","finalText":"Final answer"}
"#;
        let want = [
            phase("Model: deepseek/test"),
            call("b", "Grep", "test", "test"),
            call("a", "Read", "test.go", "test.go"),
            result("b", "Invalid search", true),
            result("a", "package test", false),
            phase("Model: fallback/test"),
            call("", "Read", "Reading other.go", ""),
            call("c", "Bash", "go test ./...", "go test ./..."),
            result("c", "needs --yolo", true),
            call("d", "Write", "", ""),
            result("d", "denied by Command Code", true),
            What::Text { text: "Final answer".into() },
        ];
        assert_eq!(render(CommandCode::default(), lines), want);
    }

    #[test]
    fn codex() {
        let lines = r#"
{"type":"thread.started"}
{"type":"turn.started"}
{"type":"item.started","item":{"id":"1","type":"command_execution","command":"git  status"}}
{"type":"item.completed","item":{"id":"1","type":"command_execution","exit_code":0,"aggregated_output":"clean"}}
{"type":"item.completed","item":{"id":"2","type":"command_execution","exit_code":1,"aggregated_output":null}}
{"type":"item.started","item":{"id":"3","type":"mcp_tool_call","server":"db","tool":"query","arguments":{"sql":"x"}}}
{"type":"item.completed","item":{"id":"3","type":"mcp_tool_call","status":"failed","exit_code":null}}
{"type":"item.completed","item":{"id":"4","type":"agent_message","text":" Finished "}}
{"type":"item.completed","item":{"id":"5","type":"agent_message","text":" "}}
{"type":"turn.completed"}
"#;
        let want = [
            phase("Codex session started"),
            phase("Waiting for Codex"),
            call("1", "Bash", "git status", "git  status"),
            result("1", "clean", false),
            result("2", "", true),
            call("3", "db/query", "", r#"{"sql":"x"}"#),
            result("3", "", true),
            What::Text { text: "Finished".into() },
        ];
        assert_eq!(render(Codex::default(), lines), want);
    }

    #[test]
    fn codex_failures() {
        let mut codex = Codex::default();
        assert_eq!(codex.failure(), None);
        codex.line(&json(br#"{"type":"turn.failed"}"#).unwrap());
        assert_eq!(codex.failure(), Some("the turn failed"));
        codex.line(&json(br#"{"type":"turn.failed","error":{"message":"no quota"}}"#).unwrap());
        assert_eq!(codex.failure(), Some("no quota"));
    }
}
