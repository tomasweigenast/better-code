//! What sessions and the agents that they delegated to say to each other.

use anyhow::{Context, Result, bail};
use bc_domain::redact::redact;
use bc_proto::{AgentMessage, MessageKind};
use rusqlite::{Params, Row, params};

use crate::{Store, removed};

const COLUMNS: &str = "id, agent, session, to_agent, kind, text, at, read";

const KINDS: [(MessageKind, &str); 3] =
    [(MessageKind::Text, "text"), (MessageKind::End, "end"), (MessageKind::Stalled, "stalled")];

impl Store {
    /// Saves it and gives it its id. Secrets are not kept.
    pub fn add_message(&self, message: AgentMessage) -> Result<AgentMessage> {
        let m = &message;
        let kind = KINDS.iter().find(|(kind, _)| *kind == m.kind).map_or("text", |(_, name)| name);
        let conn = self.conn.lock();
        let added = conn.execute(
            "INSERT INTO messages (agent, session, to_agent, kind, text, at, read)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![m.agent, m.session, m.to_agent, kind, redact(&m.text), m.at, m.read],
        );
        match added {
            Err(e) if removed(&e) => bail!("cannot save the message: its agent or its session was removed"),
            added => added.context("cannot save the message")?,
        };
        Ok(AgentMessage { id: conn.last_insert_rowid(), ..message })
    }

    /// All that nobody read yet, oldest first.
    pub fn unread_messages(&self) -> Result<Vec<AgentMessage>> {
        self.read_messages("read = 0 ORDER BY id", [])
    }

    /// The last ones that an agent got, oldest first.
    pub fn messages_to_agent(&self, agent: &str, limit: u32) -> Result<Vec<AgentMessage>> {
        self.last_messages("agent = ?1 AND to_agent = 1", agent, limit)
    }

    /// The last ones that a session got, oldest first.
    pub fn messages_to_session(&self, session: &str, limit: u32) -> Result<Vec<AgentMessage>> {
        self.last_messages("session = ?1 AND to_agent = 0", session, limit)
    }

    /// All of them or none.
    pub fn mark_read(&self, messages: &[AgentMessage]) -> Result<()> {
        self.write(|db| {
            let mut mark = db.prepare_cached("UPDATE messages SET read = 1 WHERE id = ?1")?;
            for message in messages {
                mark.execute([message.id])?;
            }
            Ok(())
        })
    }

    fn last_messages(&self, which: &str, whose: &str, limit: u32) -> Result<Vec<AgentMessage>> {
        let mut messages =
            self.read_messages(&format!("{which} ORDER BY id DESC LIMIT ?2"), params![whose, limit])?;
        messages.reverse();
        Ok(messages)
    }

    fn read_messages(&self, which: &str, params: impl Params) -> Result<Vec<AgentMessage>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!("SELECT {COLUMNS} FROM messages WHERE {which}"))?;
        let messages = query.query_map(params, read_message)?;
        Ok(messages.collect::<rusqlite::Result<_>>()?)
    }
}

fn read_message(r: &Row) -> rusqlite::Result<AgentMessage> {
    let kind: String = r.get(4)?;
    Ok(AgentMessage {
        id: r.get(0)?,
        agent: r.get(1)?,
        session: r.get(2)?,
        to_agent: r.get(3)?,
        kind: KINDS.iter().find(|(_, name)| *name == kind).map_or(MessageKind::Text, |(kind, _)| *kind),
        text: r.get(5)?,
        at: r.get(6)?,
        read: r.get(7)?,
    })
}
