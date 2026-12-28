//! What a session and the agents that it delegated to say to each other.

use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;
use serde_json::{Value, json};

use crate::harness::{Client, Core, WAIT};

struct Talk {
    core: Core,
    c: Client,
    session: Session,
}

impl Talk {
    /// A session of Claude that waits for the user.
    fn new() -> Self {
        let core = Core::new();
        let mut c = core.connect();
        let project = core.project();
        let spec = core.script("helper", "say working; wait_for go-$BC_AGENT_ID; answer 'all done'");
        c.ok(Request::SetBackend { name: "helper".into(), spec: Some(spec) });
        let place = Place::Folder(project.folders[0].id);
        let session = c.start(place, SessionKind::Claude, &[]);
        c.wait_text(&session.id, "ready");
        c.hook(&session.id, "SessionStart", json!({"source": "startup"}));
        c.wait_session(&session.id, |s| s.live.state == Activity::Idle);
        Self { core, c, session }
    }

    fn origin(&self) -> Origin {
        Origin {
            session: Some(self.session.id.clone()),
            directory: self.core.path("api"),
            ..Origin::default()
        }
    }

    fn by(agent: &Agent) -> Origin {
        Origin { agent: Some(agent.id.clone()), directory: agent.cwd.clone(), ..Origin::default() }
    }

    fn delegate_from(&mut self, origin: Origin, notify: bool) -> Agent {
        self.c.agent(Request::StartAgent(StartAgent {
            origin,
            role: "explore".into(),
            brief: "look".into(),
            files: vec![],
            choice: AgentChoice { backend: Some("helper".into()), ..AgentChoice::default() },
            notify,
        }))
    }

    fn delegate(&mut self, notify: bool) -> Agent {
        self.delegate_from(self.origin(), notify)
    }

    fn sends(&mut self, origin: Origin, to: &str, text: &str) -> Request {
        Request::SendMessage { origin, to: to.into(), text: text.into() }
    }

    #[track_caller]
    fn says(&mut self, agent: &Agent, text: &str) {
        let request = self.sends(Self::by(agent), "parent", text);
        assert!(matches!(self.c.ask(request), Reply::Messages(sent) if sent.len() == 1));
    }

    /// What the hook of an agent answers.
    fn agent_hook(&mut self, agent: &Agent, event: &str) -> Option<Value> {
        let payload = json!({"tool_name": "Read", "cwd": agent.cwd});
        let hook = Request::AgentHook { agent: agent.id.clone(), event: event.into(), payload };
        let Reply::Hook(HookOutput { stdout }) = self.c.ask(hook) else { panic!() };
        stdout
    }

    /// What the hook of the session answers.
    fn session_hook(&mut self, event: &str, payload: Value) -> Option<Value> {
        let hook =
            Request::Hook { session: self.session.id.clone(), run: None, event: event.into(), payload };
        let Reply::Hook(HookOutput { stdout }) = self.c.ask(hook) else { panic!() };
        stdout
    }

    fn received(&mut self, origin: Origin, agent: Option<&Agent>, unread: bool) -> Vec<AgentMessage> {
        let agent = agent.map(|agent| agent.id.clone());
        let Reply::Messages(all) = self.c.ask(Request::Messages { origin, agent, unread, waits: false })
        else {
            panic!()
        };
        all
    }

    fn ends(&mut self, agent: &Agent) {
        self.core.touch(&format!("go-{}", agent.id));
        self.c.wait_agent(&agent.id, |agent| !agent.active());
    }

    fn input(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(self.core.path("input")).unwrap_or_default()).into_owned()
    }

    /// Waits until it is typed in the session, and returns all that was.
    #[track_caller]
    fn typed(&self, text: &str) -> String {
        let end = Instant::now() + WAIT;
        while !self.input().contains(text) {
            assert!(Instant::now() < end, "no {text:?} in {:?}", self.input());
            thread::sleep(Duration::from_millis(5));
        }
        // The whole paste.
        while !self.input().trim_end().ends_with("\x1b[201~") {
            assert!(Instant::now() < end, "{:?}", self.input());
            thread::sleep(Duration::from_millis(5));
        }
        let input = self.input();
        let last = input.rsplit("\x1b[200~").next().unwrap();
        last.split("\x1b[201~").next().unwrap().to_owned()
    }

    /// Time for what must not happen.
    fn not_typed(&self, text: &str) {
        thread::sleep(Duration::from_millis(200));
        assert!(!self.input().contains(text), "{:?}", self.input());
    }
}

#[test]
fn a_session_writes_to_its_agent() {
    let mut t = Talk::new();
    let agent = t.delegate(false);
    let request = t.sends(t.origin(), &agent.id, "only the api");
    t.c.ask(request);
    let told = t.agent_hook(&agent, "PostToolUse").expect("the message").to_string();
    assert!(told.contains("additionalContext") && told.contains("only the api"), "{told}");
    assert!(told.contains("Message from the session"), "{told}");
    assert_eq!(t.agent_hook(&agent, "PostToolUse"), None, "it comes once");
    assert_eq!(t.agent_hook(&agent, "Stop"), None);

    // It doesn't end before it reads the ones that are left.
    let request = t.sends(t.origin(), &agent.id, "and the web");
    t.c.ask(request);
    let told = t.agent_hook(&agent, "Stop").expect("the message");
    assert_eq!(told["decision"], "block");
    assert!(told["reason"].as_str().unwrap().contains("and the web"), "{told}");
    let listed = t.received(Talk::by(&agent), None, false);
    let listed: Vec<_> = listed.iter().map(|m| (m.text.as_str(), m.read)).collect();
    assert_eq!(listed, [("only the api", true), ("and the web", true)]);
}

#[test]
fn an_agent_writes_to_a_session_that_does_nothing() {
    let mut t = Talk::new();
    let agent = t.delegate(false);
    t.says(&agent, "which port?");
    let prompt = t.typed("which port?");
    assert!(prompt.contains(&agent.id) && prompt.contains("The user did not write it"), "{prompt}");
    assert!(t.received(t.origin(), None, false).iter().all(|message| !message.read));
    t.session_hook("UserPromptSubmit", json!({"prompt": prompt}));
    assert!(t.received(t.origin(), None, true).is_empty(), "it is read");
    t.session_hook("Stop", json!({}));
    t.not_typed("which port?\u{0}");
    assert_eq!(t.input().matches("which port?").count(), 1);
}

#[test]
fn an_agent_writes_to_a_session_that_works() {
    let mut t = Talk::new();
    let agent = t.delegate(false);
    t.session_hook("UserPromptSubmit", json!({"prompt": "work"}));
    t.says(&agent, "which port?");
    t.not_typed("which port?");
    let told = t.session_hook("PostToolUse", json!({"tool_name": "Read"})).expect("the message");
    assert!(told.to_string().contains("which port?"), "{told}");
    assert_eq!(t.session_hook("PostToolUse", json!({"tool_name": "Read"})), None);

    // Without more tools, when its turn ends.
    t.says(&agent, "which host?");
    t.session_hook("Stop", json!({}));
    t.typed("which host?");
}

#[test]
fn nothing_is_typed_over_a_dialog() {
    let mut t = Talk::new();
    let agent = t.delegate(false);
    let mut waiting = t.core.connect();
    let id = t.session.id.clone();
    let asked = thread::spawn(move || {
        let payload = json!({"tool_name": "Bash", "tool_input": {"command": "ls"}, "tool_use_id": "t"});
        waiting.ask(Request::Hook { session: id, run: None, event: "PermissionRequest".into(), payload })
    });
    t.c.wait_session(&t.session.id.clone(), |s| s.live.state == Activity::Permission);
    t.says(&agent, "which port?");
    t.not_typed("which port?");
    t.session_hook("Stop", json!({}));
    t.typed("which port?");
    asked.join().unwrap();
}

#[test]
fn only_a_session_and_its_agents_can_write_to_each_other() {
    let mut t = Talk::new();
    let agent = t.delegate(false);
    let of_the_user = t.delegate_from(Origin { session: None, ..t.origin() }, true);
    assert_eq!((agent.delegated, of_the_user.delegated), (Delegated::Yes, Delegated::No));
    let project = t.c.snapshot().projects[0].clone();
    let place = Place::Folder(project.folders[0].id);
    let other = t.c.start(place, SessionKind::Claude, &[]);
    let other = Origin { session: Some(other.id), ..t.origin() };
    let user = Origin { session: None, ..t.origin() };
    let cases = [
        (other, agent.id.clone(), "is not one that this session delegated to"),
        (t.origin(), of_the_user.id.clone(), "is not one that this session delegated to"),
        (user, agent.id.clone(), "only a session"),
        (Talk::by(&agent), of_the_user.id.clone(), "only write to `parent`"),
        (Talk::by(&of_the_user), "parent".into(), "only a session"),
    ];
    for (origin, to, why) in cases {
        let request = t.sends(origin, &to, "x");
        let error = t.c.error(request);
        assert!(error.contains(why), "{error}");
    }
    let request = t.sends(t.origin(), &agent.id, "  ");
    assert!(t.c.error(request).contains("empty"));
    t.ends(&agent);
    let request = t.sends(t.origin(), &agent.id, "x");
    assert!(t.c.error(request).contains("has ended"));
}

#[test]
fn a_session_is_told_once_that_an_agent_ended() {
    let mut t = Talk::new();
    let agent = t.delegate(true);
    assert_eq!(agent.delegated, Delegated::Notify);
    t.ends(&agent);
    let prompt = t.typed("all done");
    assert!(prompt.contains(&agent.id) && prompt.contains("finished"), "{prompt}");
    t.session_hook("UserPromptSubmit", json!({"prompt": prompt}));
    t.session_hook("Stop", json!({}));
    t.not_typed("\u{0}");
    assert_eq!(t.input().matches("all done").count(), 1);
}

#[test]
fn who_waits_for_an_agent_is_not_told_again() {
    let mut t = Talk::new();
    t.session_hook("UserPromptSubmit", json!({"prompt": "work"}));
    // One that it waited for from the start, and one that it went back to.
    let (waited, went_back) = (t.delegate(false), t.delegate(true));
    t.ends(&waited);
    t.ends(&went_back);
    assert_eq!(t.received(t.origin(), Some(&waited), true), []);
    let taken = t.received(t.origin(), Some(&went_back), true);
    assert_eq!(taken.iter().map(|m| m.kind).collect::<Vec<_>>(), [MessageKind::End]);
    t.session_hook("Stop", json!({}));
    t.not_typed("all done");
}

#[test]
fn who_stops_waiting_is_told() {
    let mut t = Talk::new();
    let (working, ended) = (t.delegate(false), t.delegate(false));
    t.ends(&ended);
    t.c.ok(Request::NotifyEnd { origin: t.origin(), agent: ended.id.clone() });
    t.typed(&ended.id);
    t.c.ok(Request::NotifyEnd { origin: t.origin(), agent: working.id.clone() });
    t.c.wait_agent(&working.id, |agent| agent.delegated == Delegated::Notify);
    t.ends(&working);
    t.c.ok(Request::NotifyEnd { origin: t.origin(), agent: working.id.clone() });
    let told = t.received(t.origin(), Some(&working), false);
    assert_eq!(told.len(), 1, "{told:?}");
}

#[test]
fn messages_outlive_the_core() {
    let mut t = Talk::new();
    let agent = t.delegate(true);
    t.session_hook("UserPromptSubmit", json!({"prompt": "work"}));
    t.says(&agent, "which port?");
    t.core.restart();
    t.c = t.core.connect();
    let told = t.received(t.origin(), None, true);
    let told: Vec<_> = told.iter().map(|m| (m.kind, m.text.contains("interrupted"))).collect();
    assert_eq!(told, [(MessageKind::Text, false), (MessageKind::End, true)]);
}
