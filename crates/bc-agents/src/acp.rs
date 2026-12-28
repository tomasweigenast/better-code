//! Agents that speak the Agent Client Protocol: JSON-RPC, one message per line.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use bc_proto::What;
use serde_json::{Value, json};

use crate::permission::{Decision, Rules, ToolCall};
use crate::process::{Framing, LINE_MAX, Message, Process, Signal};
use crate::run::{Attempt, Run, RunError};
use crate::spec::{AcpPolicy, ExecSpec};
use crate::tail::Tail;
use crate::transcript::{cut, head, json, summary, text, texts};

/// For ending by itself, once it is told to.
const GOODBYE: Duration = Duration::from_millis(250);

pub(crate) fn run(spec: &ExecSpec, run: &mut Run) -> Result<String, RunError> {
    let attempt = run.attempt;
    let mut process =
        run.spawn(&spec.command, &attempt.exec_args(spec), attempt.env(Some(spec)), Framing::Lines)?;
    let mut client = Client {
        policy: attempt.request.acp_policy.or(spec.acp_policy).unwrap_or_default(),
        spec,
        run,
        process: &mut process,
        id: 0,
        session: String::new(),
        asked: Vec::new(),
        answer: String::new(),
        segment: String::new(),
        stderr: Tail::new(8 << 10),
    };
    let result = client.turn();
    client.flush();
    if result.is_err() && !client.session.is_empty() {
        client.send(json!({"method": "session/cancel", "params": {"sessionId": client.session}}));
    }
    let Client { answer, stderr, .. } = client;
    process.remember_tree();
    process.close_stdin();
    process.wait(GOODBYE);
    let _ = process.end();
    match result {
        Ok(()) => Ok(answer.trim().to_owned()),
        Err(RunError::Failed(message)) => {
            let stderr = stderr.text();
            let detail = if stderr.is_empty() { message } else { format!("{message} ({stderr})") };
            Err(run.failed(&detail, &answer))
        }
        Err(stopped) => Err(stopped),
    }
}

/// The user's prompt for an ACP agent, which says what it may do.
fn prompt(attempt: &Attempt, spec: &ExecSpec, policy: AcpPolicy) -> Result<String, RunError> {
    let mut prompt = attempt.prompt();
    if attempt.request.role.name == "tests" && policy != AcpPolicy::Manual {
        let commands: Vec<_> = spec.acp_allow_commands.iter().map(|command| format!("- {command}")).collect();
        let strict = if policy == AcpPolicy::Strict { "yes" } else { "" };
        prompt.push_str("\n\n");
        prompt.push_str(
            &attempt
                .prompts
                .render("agent.acp_permissions", &[("commands", &commands.join("\n")), ("strict", strict)])?,
        );
    }
    Ok(prompt)
}

struct Client<'c, 'a> {
    spec: &'c ExecSpec,
    policy: AcpPolicy,
    run: &'c mut Run<'a>,
    process: &'c mut Process,
    /// Of the last request.
    id: u64,
    session: String,
    /// Permission requests that wait for the user.
    asked: Vec<(Value, Value)>,
    answer: String,
    /// What it is writing: it comes in pieces.
    segment: String,
    stderr: Tail,
}

impl Client<'_, '_> {
    fn turn(&mut self) -> Result<(), RunError> {
        let attempt = self.run.attempt;
        let hello = self.call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {"name": "better-code", "version": env!("CARGO_PKG_VERSION")},
            }),
        )?;
        if hello["protocolVersion"] != 1 {
            return Err(failed(format!("unsupported ACP version {}", hello["protocolVersion"])));
        }
        let mut session = self.call("session/new", json!({"cwd": attempt.cwd, "mcpServers": []}))?;
        self.session = text(&session, "/sessionId").into();
        if self.session.is_empty() {
            return Err(failed("ACP did not return a session"));
        }
        // Whatever the user has set for themselves, here it must ask.
        self.call("session/set_mode", json!({"sessionId": self.session, "modeId": "default"}))?;
        self.configure(&mut session, "model", &attempt.model, true)?;
        self.configure(&mut session, "effort", &attempt.effort, attempt.effort_chosen)?;

        self.run.emit(What::Phase { text: format!("Waiting for {}", attempt.backend) });
        let prompt = prompt(attempt, self.spec, self.policy)?;
        let blocks = json!([{"type": "text", "text": prompt}]);
        let turn = self.call("session/prompt", json!({"sessionId": self.session, "prompt": blocks}))?;
        match text(&turn, "/stopReason") {
            "end_turn" if self.answer.is_empty() && self.segment.trim().is_empty() => {
                Err(failed("the turn finished without an answer"))
            }
            "end_turn" => Ok(()),
            reason => Err(failed(format!("the turn stopped with \"{reason}\""))),
        }
    }

    /// Sets an option of the session, if it does not have that value.
    fn configure(
        &mut self,
        session: &mut Value,
        key: &str,
        value: &str,
        required: bool,
    ) -> Result<(), RunError> {
        if value.is_empty() {
            return Ok(());
        }
        let mut options = session["configOptions"].as_array().into_iter().flatten();
        let Some(option) = options.find(|option| option["id"] == key) else {
            let missing = failed(format!("the agent has no {key} option for \"{value}\""));
            return if required { Err(missing) } else { Ok(()) };
        };
        if option["currentValue"] == value {
            return Ok(());
        }
        let params = json!({"sessionId": self.session, "configId": key, "value": value});
        match self.call("session/set_config_option", params) {
            Ok(mut result) => {
                // The model may change the efforts that there are.
                if result["configOptions"].is_array() {
                    session["configOptions"] = result["configOptions"].take();
                }
                Ok(())
            }
            Err(RunError::Failed(message)) if !required => {
                self.run.emit(What::Note { text: format!("The agent kept its own {key}: {message}") });
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        self.process.write(format!("{message}\n").into_bytes());
    }

    /// Sends a request and attends to the agent until it answers it.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, RunError> {
        self.id += 1;
        self.send(json!({"id": self.id, "method": method, "params": params}));
        loop {
            let line = match self.run.next(self.process)? {
                Some(Message::Stdout(line)) => line,
                Some(Message::Decision { id, allow }) => {
                    self.decided(&id, allow);
                    continue;
                }
                Some(Message::Stderr(bytes)) => {
                    self.stderr.push(&bytes);
                    continue;
                }
                Some(Message::Skipped) => {
                    self.run.skipped();
                    continue;
                }
                None => {
                    let status = self.process.end().map(|status| status.to_string()).unwrap_or_default();
                    return Err(failed(format!("{method}: the agent ended: {status}")));
                }
            };
            if line.trim_ascii().is_empty() {
                continue;
            }
            let Some(mut message) = json(&line) else {
                let line = String::from_utf8_lossy(&line);
                return Err(failed(format!("{method}: not an ACP message: {}", head(&line, 200))));
            };
            if !text(&message, "/method").is_empty() {
                self.attend(&message);
            } else if message["id"] == self.id {
                if !message["error"].is_null() {
                    return Err(failed(format!("{method}: {}", text(&message, "/error/message"))));
                }
                return match message["result"].take() {
                    Value::Null => Err(failed(format!("{method}: the answer has no result"))),
                    result => Ok(result),
                };
            }
        }
    }

    /// Something that the agent asks or tells us.
    fn attend(&mut self, message: &Value) {
        let (id, method) = (&message["id"], text(message, "/method"));
        match (id, method) {
            (Value::Null, "session/update") => self.update(&message["params"]),
            (Value::Null, _) => {}
            (_, "session/request_permission") => self.permission(id, &message["params"]),
            _ => self.send(json!({"id": id, "error": {"code": -32601, "message": "method not available"}})),
        }
    }

    fn update(&mut self, params: &Value) {
        if self.session.is_empty() || params["sessionId"] != self.session.as_str() {
            return;
        }
        let update = &params["update"];
        let id = text(update, "/toolCallId");
        match text(update, "/sessionUpdate") {
            "agent_message_chunk" if text(update, "/content/type") == "text" => {
                let piece = text(update, "/content/text");
                if self.segment.len() + piece.len() <= LINE_MAX {
                    self.segment.push_str(piece);
                }
            }
            "tool_call" => {
                self.flush();
                let call = ToolCall(update);
                let input = if call.command().is_empty() { call.file() } else { call.command() };
                self.run.emit(What::Tool {
                    id: id.into(),
                    name: call.kind().into(),
                    summary: summary(if input.is_empty() { text(update, "/title") } else { input }),
                    input: cut(input),
                });
            }
            "tool_call_update" => {
                let status = text(update, "/status");
                if matches!(status, "completed" | "failed") {
                    let items = update["content"].as_array().into_iter().flatten();
                    let contents: Value = items.map(|item| item["content"].clone()).collect();
                    let output = texts(Some(&contents)).collect::<Vec<_>>().join("\n");
                    let error = status == "failed";
                    self.run.emit(What::ToolResult { id: id.into(), output: cut(&output), error });
                }
            }
            _ => {}
        }
    }

    /// It finished writing something.
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.segment);
        if text.trim().is_empty() {
            return;
        }
        if !self.answer.is_empty() {
            self.answer.push_str("\n\n");
        }
        self.answer.push_str(&text);
        self.run.emit(What::Text { text });
    }

    fn permission(&mut self, id: &Value, params: &Value) {
        let request = self.run.attempt.request;
        if self.session.is_empty() || params["sessionId"] != self.session.as_str() {
            return self.reply(id, params, false, "another session");
        }
        let rules = Rules {
            policy: self.policy,
            role: &request.role.name,
            root: Path::new(&self.run.attempt.cwd),
            commands: &self.spec.acp_allow_commands,
        };
        let call = ToolCall(&params["toolCall"]);
        let ask = match rules.decide(call) {
            Decision::Allow => return self.reply(id, params, true, "allowed for tests"),
            Decision::Deny => None,
            // No use in asking for what cannot be granted just once.
            Decision::Ask => request.approve.as_ref().filter(|_| option(params, "allow_once").is_some()),
        };
        let Some(approve) = ask else {
            self.run.denied(call.describe());
            return self.reply(id, params, false, "not allowed beforehand");
        };
        self.asked.push((id.clone(), params.clone()));
        self.run.watch.waiting = self.asked.len();
        let (approve, action) = (Arc::clone(approve), call.describe());
        let (id, sender) = (id.clone(), self.process.sender());
        // It may take hours, and the agent goes on meanwhile.
        thread::spawn(move || {
            let allow = catch_unwind(AssertUnwindSafe(|| approve(&action))).unwrap_or(false);
            let _ = sender.send(Signal::Message(Message::Decision { id, allow }));
        });
    }

    fn decided(&mut self, id: &Value, allow: bool) {
        if let Some(index) = self.asked.iter().position(|(asked, _)| asked == id) {
            let (id, params) = self.asked.remove(index);
            self.run.watch.waiting = self.asked.len();
            self.reply(&id, &params, allow, "by the user");
        }
    }

    fn reply(&mut self, id: &Value, params: &Value, allow: bool, why: &str) {
        let option = option(params, if allow { "allow_once" } else { "reject_once" });
        let outcome = match option {
            Some(option) => json!({"outcome": "selected", "optionId": option}),
            None => json!({"outcome": "cancelled"}),
        };
        let label = if allow && option.is_some() { "Approved once" } else { "Denied" };
        let action = cut(&ToolCall(&params["toolCall"]).describe());
        self.send(json!({"id": id, "result": {"outcome": outcome}}));
        self.run.emit(What::Note { text: format!("{label} ({why}): {action}") });
    }
}

/// The id of the option of a kind that a permission request offers.
fn option<'a>(params: &'a Value, kind: &str) -> Option<&'a str> {
    let mut options = params["options"].as_array()?.iter();
    options.find(|option| option["kind"] == kind)?["optionId"].as_str().filter(|id| !id.is_empty())
}

fn failed(message: impl Into<String>) -> RunError {
    RunError::Failed(message.into())
}
