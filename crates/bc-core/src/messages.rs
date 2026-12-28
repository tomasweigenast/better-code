//! What a session and the agents that it delegated to say to each other.
//!
//! Whoever works gets its messages from its hooks: after a tool call or, an
//! agent, before it ends. A session that does nothing gets them typed. The ones
//! that nobody read are in [`State::mail`], and in the store.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::redact::redact;
use bc_proto::{
    Activity, Agent, AgentMessage, AgentStatus, Delegated, Entry, MessageKind, Origin, SessionKind, Stage,
    What, now,
};

use crate::core::State;
use crate::live::clip;
use crate::notes::Caller;
use crate::sessions::dialog_open;
use crate::{Core, log};

/// How long a session can take to say that it got what was typed.
const RECEIVE_TIME: Duration = Duration::from_secs(30);
/// A message is typed in a terminal, and is read by a model.
const TEXT_MAX: usize = 20_000;
/// Of an answer, what the session is told. `bcode agents wait` has it all.
const ANSWER_MAX: usize = 6_000;
/// Messages that are listed.
const LISTED: u32 = 50;

/// Whose messages they are.
#[derive(Clone, Copy)]
pub(crate) enum Reader<'a> {
    Agent(&'a str),
    /// Only from one of its agents, if it says which.
    Session(&'a str, Option<&'a str>),
}

impl Reader<'_> {
    fn gets(self, message: &AgentMessage) -> bool {
        match self {
            Self::Agent(id) => message.to_agent && message.agent == id,
            Self::Session(id, from) => {
                !message.to_agent && message.session == id && from.is_none_or(|from| message.agent == from)
            }
        }
    }
}

/// Messages that were typed in a session, which has not said that it got them.
pub(crate) struct Typed {
    messages: Vec<AgentMessage>,
    text: String,
    until: Instant,
}

impl Typed {
    /// Whether nothing else may be typed yet.
    pub fn is_arriving(&self) -> bool {
        Instant::now() < self.until
    }
}

/// Without what a terminal may change in a text.
fn squash(text: &str) -> String {
    text.split_whitespace().collect()
}

impl State {
    fn has_mail(&self, reader: Reader) -> bool {
        self.mail.iter().any(|message| reader.gets(message))
    }

    /// What a session waits for before its task goes on: the agents that tell
    /// it when they end, and what it did not read.
    pub(crate) fn awaited(&self, session: &str) -> Vec<String> {
        let tells = |a: &&Agent| {
            a.active() && a.delegated == Delegated::Notify && a.session.as_deref() == Some(session)
        };
        let agents = self.snapshot.agents.iter().filter(tells);
        let mut awaited: Vec<_> = agents.map(|a| format!("agent {} ({})", a.id, a.role)).collect();
        if awaited.is_empty() && self.has_mail(Reader::Session(session, None)) {
            awaited.push("a message of an agent".into());
        }
        awaited
    }

    /// Whether a prompt of a session is what was typed for it. Then those
    /// messages are read.
    fn arrived(&mut self, session: &str, prompt: &str) -> Option<(Vec<AgentMessage>, bool)> {
        let process = self.processes.get_mut(session)?;
        let (prompt, text) = (squash(prompt), squash(&process.typed.as_ref()?.text));
        // The user may have had something written, which goes with it.
        let at = prompt.find(&text)?;
        let typed = process.typed.take()?;
        self.mail.retain(|message| typed.messages.iter().all(|typed| typed.id != message.id));
        Some((typed.messages, at == 0 && prompt.len() == text.len()))
    }

    /// Whether a message can be typed in a session now.
    fn takes_mail(&self, id: &str) -> bool {
        let Some(session) = self.snapshot.session(id) else { return false };
        let free = matches!(session.live.state, Activity::Idle | Activity::Waiting | Activity::Background);
        // Until it says something, it may be asking whether to trust the folder.
        let there = self.processes.get(id).is_some_and(|p| p.hooked && p.typed.is_none());
        let flow = self.session_flow(id).and_then(|id| self.flows.get(&id));
        let is_told = flow.is_some_and(|flow| {
            let stage = flow.flow().stage;
            // Its conversation is about to be another one.
            matches!(stage, Stage::Committing | Stage::Clearing)
                || stage != Stage::Stopped && flow.machine.unsent().is_some()
        });
        free && there && !is_told && !dialog_open(self, id)
    }
}

impl Core {
    pub(crate) fn send_message(
        self: &Arc<Self>,
        origin: &Origin,
        to: &str,
        text: &str,
    ) -> Result<AgentMessage> {
        let text = text.trim();
        ensure!(!text.is_empty(), "the message is empty");
        ensure!(
            text.len() <= TEXT_MAX,
            "the message is too long ({} bytes, at most {TEXT_MAX}): put it in a note and send its id",
            text.len()
        );
        let Caller { agent, session, .. } = self.caller(origin)?;
        let session = session.context("only a session and the agents that it delegated to have messages")?;
        let to_agent = agent.is_none();
        let agent = match agent {
            Some(agent) => {
                ensure!(
                    to == "parent",
                    "an agent can only write to `parent`, the session that gave it its work"
                );
                ensure!(
                    agent.delegated != Delegated::No,
                    "no session delegated to you: nobody would read it"
                );
                ensure!(
                    session.running() && session.kind == SessionKind::Claude,
                    "the session that gave you this work can't read it any more: say it in your answer"
                );
                agent
            }
            None => {
                let agent = self.existing_agent(to)?;
                let own = agent.session.as_ref() == Some(&session.id) && agent.delegated != Delegated::No;
                ensure!(own, "agent {to} is not one that this session delegated to");
                agent
            }
        };
        let message = {
            let mut state = self.state();
            // Nobody would read it, or answer to it.
            ensure!(state.work.contains_key(&agent.id), "agent {} has ended", agent.id);
            self.add_message(&mut state, &agent, &session.id, to_agent, MessageKind::Text, text.to_owned())?
        };
        let whose = if to_agent { "The session wrote" } else { "It wrote to the session" };
        self.note_in(&agent.id, format!("{whose}: {text}"));
        Ok(message)
    }

    /// Shows something in the transcript of an agent that works.
    fn note_in(&self, agent: &str, text: String) {
        let entries = self.state().work.get(agent).and_then(|work| work.entries.clone());
        if let Some(entries) = entries {
            // If the writer is gone, so is what this is for.
            let _ = entries.send(Entry { at: now(), what: What::Note { text } });
        }
    }

    fn add_message(
        self: &Arc<Self>,
        state: &mut State,
        agent: &Agent,
        session: &str,
        to_agent: bool,
        kind: MessageKind,
        text: String,
    ) -> Result<AgentMessage> {
        let message = self.store.add_message(AgentMessage {
            id: 0,
            agent: agent.id.clone(),
            session: session.to_owned(),
            to_agent,
            kind,
            text,
            at: now(),
            read: false,
        })?;
        state.mail.push(message.clone());
        self.changed.notify_all();
        if !to_agent {
            self.deliver(state, session);
        }
        Ok(message)
    }

    /// What whoever asks was told.
    pub(crate) fn messages(
        &self,
        origin: &Origin,
        from: Option<&str>,
        unread: bool,
        waits: bool,
    ) -> Result<Vec<AgentMessage>> {
        let Caller { agent, session, .. } = self.caller(origin)?;
        let reader = match (&agent, &session) {
            (Some(agent), _) => Reader::Agent(&agent.id),
            (None, Some(session)) => Reader::Session(&session.id, from),
            (None, None) => bail!("only a session and the agents that it delegated to have messages"),
        };
        let mut state = self.state();
        if let Some(work) = agent.as_ref().filter(|_| waits).and_then(|a| state.work.get_mut(&a.id)) {
            work.listened = Some(Instant::now());
        }
        let last = match reader {
            _ if unread => None,
            Reader::Agent(id) => Some(self.store.messages_to_agent(id, LISTED)?),
            Reader::Session(id, _) => Some(self.store.messages_to_session(id, LISTED)?),
        };
        let new = self.take_mail(&mut state, reader);
        Ok(last.map_or(new, |last| last.into_iter().filter(|message| reader.gets(message)).collect()))
    }

    /// The messages that were not read, which are from now on.
    fn take_mail(&self, state: &mut State, reader: Reader) -> Vec<AgentMessage> {
        let (taken, left) = std::mem::take(&mut state.mail).into_iter().partition(|m| reader.gets(m));
        state.mail = left;
        self.were_read(&taken);
        taken
    }

    fn were_read(&self, messages: &[AgentMessage]) {
        if !messages.is_empty()
            && let Err(e) = self.store.mark_read(messages)
        {
            log!("marking messages as read: {e:#}");
        }
    }

    /// For the hook of whoever works: what it was not told yet.
    pub(crate) fn mail_for(&self, state: &mut State, reader: Reader) -> Option<String> {
        if let Reader::Session(id, _) = reader
            && state.processes.get(id).is_some_and(|process| process.typed.is_some())
        {
            // It is in its terminal.
            return None;
        }
        let messages = self.take_mail(state, reader);
        if messages.is_empty() { None } else { Some(self.worded(state, &messages)) }
    }

    /// How whoever gets them reads them.
    fn worded(&self, state: &State, messages: &[AgentMessage]) -> String {
        let one = |message: &AgentMessage| {
            if message.to_agent || message.kind != MessageKind::Text {
                return message.text.clone();
            }
            let id = &message.agent;
            let role = state.snapshot.agent(id).map_or("agent", |agent| &agent.role);
            format!(
                "Agent {id} ({role}) says:\n{}\n(To answer it: `bcode message send {id} \"...\"`)",
                message.text
            )
        };
        let text = messages.iter().map(one).collect::<Vec<_>>().join("\n\n");
        let to_agent = messages.iter().any(|message| message.to_agent);
        let key = if to_agent { "messages.to_agent" } else { "messages.to_session" };
        self.prompts().render(key, &[("text", &text)]).unwrap_or_else(|e| {
            log!("the prompt {key}: {e:#}");
            text
        })
    }

    /// A prompt of a session. True if it is only what agents told it, and the
    /// user wrote nothing.
    pub(crate) fn mail_arrived(&self, state: &mut State, session: &str, prompt: &str) -> bool {
        let Some((messages, alone)) = state.arrived(session, prompt) else { return false };
        self.were_read(&messages);
        self.changed.notify_all();
        alone
    }

    /// Types what a session was not told as soon as it does nothing, if nobody
    /// is at it already.
    pub(crate) fn deliver(self: &Arc<Self>, state: &mut State, session: &str) {
        if !state.has_mail(Reader::Session(session, None)) || !state.delivering.insert(session.to_owned()) {
            return;
        }
        let (core, id) = (Arc::clone(self), session.to_owned());
        let thread = thread::Builder::new().name(format!("mail-{id}"));
        if let Err(e) = thread.spawn(move || core.deliver_all(&id)) {
            log!("the messages of session {session}: {e}");
            state.delivering.remove(session);
        }
    }

    fn deliver_all(self: &Arc<Self>, id: &str) {
        let mut state = self.state();
        loop {
            let running = state.snapshot.session(id).is_some_and(|session| session.running());
            if state.closing || !running || !state.has_mail(Reader::Session(id, None)) {
                // When it is back, its first hook starts this again.
                state.delivering.remove(id);
                return;
            }
            if !state.takes_mail(id) {
                self.changed.wait(&mut state);
                continue;
            }
            drop(state);
            thread::sleep(self.config.settle);
            state = self.state();
            if !state.takes_mail(id) {
                continue;
            }
            if let Err(e) = self.type_mail(state, id) {
                log!("the messages of session {id}: {e:#}");
            }
            state = self.state();
            while let Some(typed) = state.processes.get(id).and_then(|process| process.typed.as_ref())
                && typed.is_arriving()
                && !state.closing
            {
                let until = typed.until;
                self.changed.wait_until(&mut state, until);
            }
            if state.processes.get(id).is_some_and(|process| process.typed.is_some()) {
                // Not again until a turn ends: the text may still be there.
                log!("session {id} did not take the messages of its agents: look at its terminal");
                // Somebody may wait to type something else.
                self.changed.notify_all();
            }
        }
    }

    fn type_mail(self: &Arc<Self>, mut state: parking_lot::MutexGuard<'_, State>, id: &str) -> Result<()> {
        let reader = Reader::Session(id, None);
        let messages: Vec<_> = state.mail.iter().filter(|m| reader.gets(m)).cloned().collect();
        if messages.is_empty() {
            return Ok(());
        }
        let text = self.worded(&state, &messages);
        let process = state.processes.get_mut(id).context("the session has no terminal")?;
        let terminal = Arc::clone(&process.terminal);
        let mut paste = terminal.lock().paste(&text);
        if !paste.starts_with(b"\x1b[200~") {
            // Each line would be sent by itself.
            paste = terminal.lock().paste(&text.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        let length = text.len();
        process.typed = Some(Typed { messages, text, until: Instant::now() + RECEIVE_TIME });
        terminal.write(paste);
        self.submit(state, id, length)
    }

    // What better-code says of an agent.

    /// The session stopped waiting for an agent.
    pub(crate) fn notify_end(self: &Arc<Self>, origin: &Origin, agent: &str) -> Result<()> {
        let Caller { agent: caller, session, .. } = self.caller(origin)?;
        let session = session.filter(|session| caller.is_none() && session.kind == SessionKind::Claude);
        let session = session.context("only a session of Claude can be told that an agent ended")?;
        let agent = self.existing_agent(agent)?;
        let own = agent.session.as_ref() == Some(&session.id) && agent.delegated != Delegated::No;
        ensure!(own, "agent {} is not one that this session delegated to", agent.id);
        if agent.delegated == Delegated::Notify {
            return Ok(());
        }
        let mut state = self.state();
        self.update_agent(&mut state, &agent.id, |agent| agent.delegated = Delegated::Notify);
        // It may have ended just now.
        let agent = state.snapshot.agent(&agent.id).cloned();
        if let Some(agent) = agent.filter(|agent| !agent.active()) {
            let answer = self.store.agent_answer(&agent.id)?;
            self.tell_end(&mut state, &agent, answer.as_deref());
        }
        Ok(())
    }

    /// Tells the session of an agent that it ended, if it does not wait for it.
    pub(crate) fn tell_end(self: &Arc<Self>, state: &mut State, agent: &Agent, answer: Option<&str>) {
        let missed = self.take_mail(state, Reader::Agent(&agent.id));
        let id = &agent.id;
        let mut text = format!("Agent {id} ({}: {}) ", agent.role, clip(&agent.title, 60));
        text += &match &agent.status {
            AgentStatus::Done => match answer.map(|answer| redact(answer.trim())) {
                Some(answer) if answer.chars().count() > ANSWER_MAX => format!(
                    "finished. The start of its answer, which `bcode agents wait {id}` prints whole:\n{}",
                    clip(&answer, ANSWER_MAX)
                ),
                Some(answer) if !answer.is_empty() => format!("finished. Its answer:\n{answer}"),
                _ => "finished without an answer.".into(),
            },
            AgentStatus::Failed { error } => {
                format!("failed: {}\n`bcode agents log {id}` prints what it did.", redact(error))
            }
            AgentStatus::Stopped => "was stopped by the user. Ask them how to go on.".into(),
            AgentStatus::Interrupted => {
                "was interrupted because better-code stopped. Delegate it again.".into()
            }
            AgentStatus::Running | AgentStatus::Stalled { .. } => return,
        };
        if !missed.is_empty() {
            let texts = missed.iter().map(|m| format!("\n- {}", clip(&m.text, 200))).collect::<String>();
            text += &format!("\nIt ended before it read what you wrote:{texts}");
        }
        self.tell_session_of(state, agent, MessageKind::End, text);
    }

    pub(crate) fn tell_stalled(self: &Arc<Self>, state: &mut State, agent: &Agent, detail: &str) {
        let text = format!(
            "Agent {} ({}: {}) can't go on: {}. The user decides whether to switch or stop it: don't do it \
             yourself. You are told when it ends.",
            agent.id,
            agent.role,
            clip(&agent.title, 60),
            redact(detail)
        );
        self.tell_session_of(state, agent, MessageKind::Stalled, text);
    }

    fn tell_session_of(self: &Arc<Self>, state: &mut State, agent: &Agent, kind: MessageKind, text: String) {
        let Some(session) = agent.session.as_deref().filter(|_| agent.delegated == Delegated::Notify) else {
            return;
        };
        if let Err(e) = self.add_message(state, agent, session, false, kind, text) {
            log!("telling session {session} about agent {}: {e:#}", agent.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_a_message_is() {
        let message = |to_agent| AgentMessage {
            id: 1,
            agent: "a".into(),
            session: "s".into(),
            to_agent,
            kind: MessageKind::Text,
            text: "x".into(),
            at: 0,
            read: false,
        };
        let (up, down) = (message(false), message(true));
        assert!(Reader::Agent("a").gets(&down) && !Reader::Agent("a").gets(&up));
        assert!(!Reader::Agent("b").gets(&down));
        assert!(Reader::Session("s", None).gets(&up) && !Reader::Session("s", None).gets(&down));
        assert!(Reader::Session("s", Some("a")).gets(&up) && !Reader::Session("s", Some("b")).gets(&up));
    }
}
