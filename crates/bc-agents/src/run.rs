use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use bc_proto::{Entry, Usage, What, now};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::background::Background;
use crate::command;
use crate::handoff::{Handoff, Recorder, handoff};
use crate::process::{Framing, LINE_MAX, Message, Process, Received};
use crate::registry::{Backend, CLAUDE, Kind};
use crate::spec::{AcpPolicy, ExecSpec, Transport};
use crate::watch::{Reason, Watch, human, usage_limit};
use crate::{Cancel, Prompts, Registry, Role, acp, claude, exec, subagents};

/// Decides on something that the agent wants to do. It may block.
pub type Approve = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// When the agent last waited for the user, now if it still does. None if it
/// never did.
pub type Waited = Arc<dyn Fn() -> Option<Instant> + Send + Sync>;

/// Whether the hook of the agent told anything yet.
pub type Hooked = Arc<dyn Fn() -> bool + Send + Sync>;

/// Variables that would make the agent pass for the one that started it.
const NOT_INHERITED: [&str; 5] = ["BC_SESSION", "BC_SESSION_ID", "BC_DELEGATED", "BC_ROLE", "BC_AGENT"];

/// Of what an agent was not allowed to do, the first ones tell enough.
const DENIED_MAX: usize = 20;

/// Some work for an agent.
#[derive(Clone)]
pub struct Request {
    pub role: Role,
    pub brief: String,
    /// Background that goes before the brief. Another agent that takes over
    /// gets it again.
    pub context: String,
    pub cwd: PathBuf,
    /// Other directories it may use, if the backend can be told.
    pub add_dirs: Vec<PathBuf>,
    /// Instead of the role's or the backend's.
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Defaults to `claude`.
    pub backend: Option<String>,
    /// The user's environment. The agent gets nothing of ours.
    pub env: Vec<(String, String)>,
    /// Variables of better-code, that every backend gets.
    pub vars: Vec<(String, String)>,
    /// Longest silence of an agent that works. None to wait forever.
    pub idle_timeout: Option<Duration>,
    pub on_stall: OnStall,
    /// Who it is for the `bcode` commands that it runs. Defaults to the role.
    pub name: Option<String>,
    /// More settings for Claude Code, such as hooks.
    pub claude_settings: Map<String, Value>,
    /// For an agent of Claude Code whose hook has to see [`crate::HOOKED_TOOLS`]:
    /// one that uses them without it is stopped.
    pub hooked: Option<Hooked>,
    /// Instead of the backend's.
    pub acp_policy: Option<AcpPolicy>,
    /// Decides on what ACP agents ask for. Without it, that is denied.
    pub approve: Option<Approve>,
    /// Tells its silence from the user's, for questions that we don't see.
    pub waited: Option<Waited>,
    /// From asking an agent to end to killing it.
    pub kill_grace: Duration,
}

impl Request {
    pub fn new(role: Role, brief: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            role,
            brief: brief.into(),
            context: String::new(),
            cwd: cwd.into(),
            add_dirs: vec![],
            model: None,
            effort: None,
            backend: None,
            env: vec![],
            vars: vec![],
            idle_timeout: None,
            on_stall: OnStall::default(),
            name: None,
            claude_settings: Map::new(),
            hooked: None,
            acp_policy: None,
            approve: None,
            waited: None,
            kill_grace: Duration::from_secs(2),
        }
    }
}

/// What to do with an agent that hangs or runs out of usage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnStall {
    /// Return [`RunError::Unavailable`], for the user to choose another one.
    Ask,
    /// Hand its work over to the fallbacks of its backend.
    #[default]
    Fallback,
    /// Return [`RunError::Unavailable`], and that is all.
    Fail,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A process of an agent. It ends before [`run`] returns.
    Started {
        pid: u32,
        /// Its identity, to find its commands: None if it ended already.
        identity: Option<command::Ident>,
        backend: String,
    },
    Entry(Entry),
    /// What it has in the background changed.
    Background(Background),
    /// What the backend says it used, as far as it says. Also for a run that
    /// failed, and before it does.
    Usage {
        usage: Usage,
        model: Option<String>,
    },
    /// Nothing is left of the agent. Another one may take over.
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub text: String,
    /// Who gave it: a fallback, perhaps.
    pub backend: String,
    /// None if the backend used its own.
    pub model: Option<String>,
    /// What it was not allowed to do, if the backend tells.
    pub denied: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    Cancelled,
    /// The agent works no more, but another one could go on.
    Unavailable {
        reason: Reason,
        backend: String,
        detail: String,
    },
    Failed(String),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::Unavailable { reason: Reason::Stalled, backend, detail } => {
                write!(f, "{backend}: the agent stopped responding: {detail}")
            }
            Self::Unavailable { reason: Reason::UsageLimit, backend, detail } => {
                write!(f, "{backend}: the agent hit a usage limit: {detail}")
            }
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RunError {}

impl From<anyhow::Error> for RunError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(format!("{error:#}"))
    }
}

/// Runs an agent until it answers, on this thread. When it returns, however
/// it does, nothing that the agent started in its process group is left. One that was
/// stopped leaves nothing that still descends from it either.
///
/// If its backend fails, the fallbacks try; if it hangs or runs out of usage,
/// that depends on [`Request::on_stall`].
pub fn run(
    registry: &Registry,
    prompts: &Prompts,
    request: &Request,
    cancel: &Cancel,
    mut on_event: impl FnMut(Event),
) -> Result<Answer, RunError> {
    let chain = registry.resolve(request.backend.as_deref().unwrap_or(CLAUDE))?;
    let mut brief = Cow::Borrowed(request.brief.as_str());
    let mut recorder = Recorder::default();
    let mut errors = Vec::new();
    for (i, backend) in chain.iter().enumerate() {
        let attempt = Attempt::new(prompts, request, backend, &brief, i > 0)?;
        let result = attempt.run(backend, cancel, &mut recorder, &mut on_event);
        on_event(Event::Ended);
        let error = match result {
            Ok((text, denied)) => {
                let model = Some(attempt.model).filter(|model| !model.is_empty());
                return Ok(Answer { text, backend: backend.name.into(), model, denied });
            }
            Err(error) => error,
        };
        let message = error.to_string();
        let next = chain.get(i + 1);
        match (&error, next) {
            (RunError::Cancelled, _) => return Err(error),
            (RunError::Unavailable { .. }, Some(_)) if request.on_stall == OnStall::Fallback => {
                let from = attempt.label();
                let previous = Handoff {
                    brief: &request.brief,
                    from: &from,
                    reason: &message,
                    cwd: &request.cwd,
                    env: &request.env,
                };
                brief = handoff(prompts, &previous, &recorder)?.into();
                recorder = Recorder::default();
            }
            (RunError::Unavailable { .. }, _) => return Err(error),
            (RunError::Failed(_), _) => {}
        }
        if let Some(next) = next {
            let text = format!("{message}. {} goes on.", next.name);
            on_event(Event::Entry(Entry { at: now(), what: What::Note { text } }));
        }
        errors.push(message);
    }
    Err(RunError::Failed(errors.join("; ")))
}

/// A request for one backend.
pub(crate) struct Attempt<'a> {
    pub request: &'a Request,
    pub prompts: &'a Prompts,
    pub backend: &'a str,
    pub cwd: PathBuf,
    /// The role's instructions, if it has any.
    pub system: String,
    /// The context and the brief.
    pub input: String,
    /// Empty for the backend's own, like the effort.
    pub model: String,
    pub effort: String,
    /// Whether somebody chose the effort, or it is just the role's.
    pub effort_chosen: bool,
}

impl<'a> Attempt<'a> {
    pub fn new(
        prompts: &'a Prompts,
        request: &'a Request,
        backend: &Backend<'a>,
        brief: &str,
        fallback: bool,
    ) -> anyhow::Result<Self> {
        let key = format!("role.{}", request.role.name);
        let (effort, effort_chosen) = backend.effort(request, fallback)?;
        Ok(Self {
            request,
            prompts,
            backend: backend.name,
            cwd: std::path::absolute(&request.cwd).context("resolving the directory of the agent")?,
            system: if Prompts::get(&key).is_some() { prompts.render(&key, &[])? } else { String::new() },
            input: match request.context.as_str() {
                "" => brief.to_owned(),
                context => format!("{context}\n\n{brief}"),
            },
            model: backend.model(request, fallback),
            effort,
            effort_chosen,
        })
    }

    /// Everything in one text, for backends without a system prompt.
    pub fn prompt(&self) -> String {
        match self.system.as_str() {
            "" => self.input.clone(),
            system => format!("{system}\n\n---\n\n{}", self.input),
        }
    }

    /// `backend/model`, the author of notes and commits of work.
    fn label(&self) -> String {
        match self.model.as_str() {
            "" => self.backend.to_owned(),
            model => format!("{}/{model}", self.backend),
        }
    }

    pub fn exec_args(&self, spec: &ExecSpec) -> Vec<String> {
        let dir = self.cwd.to_string_lossy();
        // Only made if some argument wants it: it may be long.
        let wants_prompt = spec.args.iter().any(|arg| arg.contains("{prompt}"));
        let prompt = if wants_prompt { self.prompt() } else { String::new() };
        let values = [
            ("{model}", self.model.as_str()),
            ("{effort}", &self.effort),
            ("{dir}", &dir),
            ("{prompt}", &prompt),
        ];
        let mut args: Vec<String> = Vec::new();
        for arg in &spec.args {
            let value = expand(arg, &values);
            let empty = value.is_empty() && !arg.is_empty();
            if empty || (self.effort.is_empty() && arg.contains("{effort}")) {
                if !arg.starts_with('-') {
                    args.pop_if(|option| option.starts_with('-'));
                }
                continue;
            }
            args.push(value);
        }
        for dir in &self.request.add_dirs {
            let dir = dir.to_string_lossy();
            args.extend(spec.add_dir_args.iter().map(|arg| expand(arg, &[("{dir}", &dir)])));
        }
        if self.request.role.edits {
            args.extend(spec.edit_args.iter().cloned());
        }
        if self.request.role.runs_commands() {
            args.extend(spec.run_args.iter().cloned());
        }
        args
    }

    /// The whole environment of the agent.
    pub fn env(&self, spec: Option<&ExecSpec>) -> BTreeMap<String, String> {
        let inherit = spec.map(|spec| spec.env.inherit.as_slice()).unwrap_or_default();
        let mut env: BTreeMap<_, _> = self
            .request
            .env
            .iter()
            .filter(|(name, _)| !NOT_INHERITED.contains(&name.as_str()))
            .filter(|(name, _)| inherit.is_empty() || inherit.contains(name))
            .cloned()
            .collect();
        if let Some(spec) = spec {
            env.extend(spec.env.values.clone());
            env.insert("NO_COLOR".into(), "1".into());
            subagents::set_env(spec, &mut env);
        }
        let name = self.request.name.as_ref().unwrap_or(&self.request.role.name);
        env.insert("BC_DELEGATED".into(), "1".into());
        env.insert("BC_ROLE".into(), name.clone());
        env.insert("BC_AGENT".into(), self.label());
        env.extend(self.request.vars.iter().cloned());
        env
    }

    fn run(
        &self,
        backend: &Backend,
        cancel: &Cancel,
        recorder: &mut Recorder,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<(String, Vec<String>), RunError> {
        let (timeout, idle) = match backend.kind {
            Kind::Claude(_) => (None, self.request.idle_timeout),
            Kind::Exec(spec) if !spec.idle_timeout.is_empty() => (spec.timeout()?, spec.idle_timeout()?),
            Kind::Exec(spec) => (spec.timeout()?, self.request.idle_timeout.filter(|_| backend.reports())),
        };
        let now = Instant::now();
        let mut run = Run {
            attempt: self,
            cancel,
            on_event,
            recorder,
            watch: Watch::new(idle, now),
            timeout: timeout.and_then(|timeout| Some((now.checked_add(timeout)?, timeout))),
            pid: None,
            denied: vec![],
        };
        let answer = match backend.kind {
            Kind::Claude(command) => claude::run(command, &mut run),
            Kind::Exec(spec) if spec.transport == Some(Transport::Acp) => acp::run(spec, &mut run),
            Kind::Exec(spec) => exec::run(spec, &mut run),
        };
        match answer {
            Ok(text) => Ok((text, std::mem::take(&mut run.denied))),
            Err(RunError::Failed(message)) => Err(RunError::Failed(format!("{}: {message}", self.backend))),
            Err(other) => Err(other),
        }
    }
}

/// Replaces all at once: the values may contain the names of others.
fn expand(arg: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let value = values.iter().find(|(name, _)| rest.starts_with(name));
        let (name, value) = value.copied().unwrap_or(("{", "{"));
        out.push_str(value);
        rest = &rest[name.len()..];
    }
    out + rest
}

/// An attempt while its process runs.
pub(crate) struct Run<'a> {
    pub attempt: &'a Attempt<'a>,
    cancel: &'a Cancel,
    on_event: &'a mut dyn FnMut(Event),
    recorder: &'a mut Recorder,
    pub watch: Watch,
    timeout: Option<(Instant, Duration)>,
    pid: Option<u32>,
    denied: Vec<String>,
}

impl Run<'_> {
    pub fn spawn(
        &mut self,
        program: &str,
        args: &[String],
        env: BTreeMap<String, String>,
        framing: Framing,
    ) -> Result<Process, RunError> {
        if self.cancel.is_cancelled() {
            return Err(RunError::Cancelled);
        }
        let mut command = Command::new(program);
        command.args(args).current_dir(&self.attempt.cwd).env_clear().envs(env);
        let process = Process::spawn(&mut command, framing, self.attempt.request.kill_grace)?;
        let pid = process.pid();
        self.pid = Some(pid);
        self.cancel.wakes(pid, process.sender());
        let identity = command::identity(pid);
        (self.on_event)(Event::Started { pid, identity, backend: self.attempt.backend.into() });
        self.emit(What::Brief {
            role: self.attempt.request.role.name.clone(),
            text: self.attempt.input.clone(),
        });
        Ok(process)
    }

    /// What the agent does next, None when it ended. The errors are reasons
    /// to stop it.
    pub fn next(&mut self, process: &mut Process) -> Result<Option<Message>, RunError> {
        loop {
            if self.cancel.is_cancelled() {
                return Err(RunError::Cancelled);
            }
            if let Some((_, limit)) = self.timeout.filter(|(at, _)| Instant::now() >= *at) {
                return Err(RunError::Failed(format!("it took more than {}", human(limit))));
            }
            let timeout = self.timeout.map(|(at, _)| at);
            let until = [timeout, self.watch.deadline()].into_iter().flatten().min();
            // Reads what there is before judging a silence, which could be ours.
            match process.recv(until) {
                Received::Message(message) => return Ok(Some(message)),
                Received::Ended => return Ok(None),
                Received::Nothing => {}
            }
            if let Some((reason, detail)) = self.watch.verdict(Instant::now()) {
                let waited = self.attempt.request.waited.as_ref().and_then(|waited| waited());
                if self.watch.waited(waited) {
                    continue;
                }
                return Err(RunError::Unavailable { reason, backend: self.attempt.backend.into(), detail });
            }
        }
    }

    /// What the backend used. Adds up with the rest of the run.
    pub fn usage(&mut self, usage: Usage) {
        let model = Some(self.attempt.model.clone()).filter(|model| !model.is_empty());
        (self.on_event)(Event::Usage { usage, model });
    }

    /// What runs in the background is not a silence of the agent.
    pub fn background(&mut self, background: Background) {
        self.watch.hold(background.waiting, Instant::now());
        (self.on_event)(Event::Background(background));
    }

    pub fn emit(&mut self, what: What) {
        self.recorder.record(&what);
        (self.on_event)(Event::Entry(Entry { at: now(), what: what.clone() }));
        self.watch.saw(&what, Instant::now());
    }

    /// Remembers what the agent was not allowed to do, once.
    pub fn denied(&mut self, what: String) {
        if self.denied.len() < DENIED_MAX && !self.denied.contains(&what) {
            self.denied.push(what);
        }
    }

    pub fn output(&mut self, text: &[u8]) {
        self.emit(What::Output { text: String::from_utf8_lossy(text).into_owned() });
    }

    pub fn skipped(&mut self) {
        let text = format!("Skipped a line of output of more than {} MB", LINE_MAX >> 20);
        self.emit(What::Note { text });
    }

    /// The error of an agent that ended badly, after saying `last`.
    pub fn failed(&self, message: &str, last: &str) -> RunError {
        match usage_limit(message).or_else(|| usage_limit(last)) {
            Some(detail) => RunError::Unavailable {
                reason: Reason::UsageLimit,
                backend: self.attempt.backend.into(),
                detail,
            },
            None => RunError::Failed(message.to_owned()),
        }
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            self.cancel.forget(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    fn attempt<R>(
        spec: Value,
        request: &Request,
        prompts: &Prompts,
        check: impl Fn(&Attempt, &ExecSpec) -> R,
    ) -> R {
        let spec: ExecSpec = serde_json::from_value(spec).unwrap();
        let backend = Backend { name: "x", kind: Kind::Exec(&spec) };
        check(&Attempt::new(prompts, request, &backend, &request.brief, false).unwrap(), &spec)
    }

    fn args(spec: Value, request: &Request) -> Vec<String> {
        attempt(spec, request, &Prompts::default(), |attempt, spec| attempt.exec_args(spec))
    }

    fn request(role: &str) -> Request {
        Request::new(Role::find(role).unwrap_or_default(), "B", "/")
    }

    #[test]
    fn empty_arguments_go_with_their_option() {
        let spec = json!({
            "command": "x",
            "args": ["run", "--model", "{model}", "--variant", "{effort}", "--dir={dir}", "{prompt}"],
            "edit_args": ["--auto"],
            "models": {"opus": "anthropic/opus"},
        });
        assert_eq!(args(spec.clone(), &request("")), ["run", "--dir=/", "B"]);
        let mut full = request("implement");
        (full.model, full.effort) = (Some("opus".into()), Some("high".into()));
        let got = args(spec.clone(), &full);
        assert_eq!(got[..6], ["run", "--model", "anthropic/opus", "--variant", "high", "--dir=/"]);
        assert!(got[6].starts_with("You are an engineer implementing") && got[6].ends_with("\n\n---\n\nB"));
        assert_eq!(got[7..], ["--auto"]);
        // The models of roles are Claude's.
        assert!(!args(spec, &request("review")).contains(&"sonnet".into()));
        assert_eq!(
            args(json!({"command": "x", "args": ["-a", "--effort={effort}", ""]}), &request("")),
            ["-a", ""]
        );
    }

    #[test]
    fn values_are_not_expanded_again() {
        let mut request = request("");
        request.brief = "use {model} and {dir}".into();
        request.model = Some("m".into());
        let got = args(json!({"command": "x", "args": ["{model}:{prompt}{", "{x}"]}), &request);
        assert_eq!(got, ["m:use {model} and {dir}{", "{x}"]);
    }

    #[test]
    fn arguments_by_role_and_directory() {
        let spec = json!({"command": "x", "args": ["-p"], "run_args": ["--yolo"], "add_dir_args": ["--add", "{dir}"]});
        assert_eq!(args(spec.clone(), &request("tests")), ["-p", "--yolo"]);
        let mut review = request("review");
        review.add_dirs = vec!["/a".into(), "/b c".into()];
        assert_eq!(args(spec, &review), ["-p", "--add", "/a", "--add", "/b c"]);
    }

    #[test]
    fn environment() {
        let mut request = request("review");
        let pairs =
            |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        request.env = pairs(&[("PATH", "/bin"), ("KEY", "1"), ("BC_SESSION", "parent"), ("BC_ROLE", "old")]);
        request.vars = pairs(&[("BC_HOME", "/bc")]);
        let env = |spec| -> Vec<String> {
            let env = attempt(spec, &request, &Prompts::default(), |attempt, spec| attempt.env(Some(spec)));
            env.into_iter().map(|(name, value)| format!("{name}={value}")).collect()
        };
        assert_eq!(
            env(json!({"command": "x", "model": "m"})),
            [
                "BC_AGENT=x/m",
                "BC_DELEGATED=1",
                "BC_HOME=/bc",
                "BC_ROLE=review",
                "KEY=1",
                "NO_COLOR=1",
                "PATH=/bin"
            ]
        );
        let some =
            json!({"command": "x", "env": {"inherit": ["PATH", "BC_SESSION", "NO"], "values": {"A": "b"}}});
        assert_eq!(
            env(some),
            [
                "A=b",
                "BC_AGENT=x",
                "BC_DELEGATED=1",
                "BC_HOME=/bc",
                "BC_ROLE=review",
                "NO_COLOR=1",
                "PATH=/bin"
            ]
        );
    }

    #[test]
    fn context_goes_before_the_brief() {
        let mut request = request("read");
        request.context = "C".into();
        let prompts = Prompts::new(HashMap::from([("role.read".into(), "S".into())]));
        let prompt = attempt(json!({"command": "x"}), &request, &prompts, |attempt, _| attempt.prompt());
        assert_eq!(prompt, "S\n\n---\n\nC\n\nB");
    }
}
