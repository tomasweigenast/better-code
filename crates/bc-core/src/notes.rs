//! What agents tell each other, and who runs a `bc` command.

use anyhow::{Result, ensure};
use bc_proto::{Agent, NOTE_TITLE_MAX, NewNote, Note, Origin, ProjectId, Session, now};
use serde_json::json;

use crate::Core;

/// Notes that are listed.
const NOTES: usize = 500;

/// Whoever runs a `bc` command, as far as we know them.
pub(crate) struct Caller {
    pub project: ProjectId,
    pub agent: Option<Agent>,
    /// For an agent, the one that started it.
    pub session: Option<Session>,
}

impl Core {
    pub(crate) fn caller(&self, origin: &Origin) -> Result<Caller> {
        let agent = origin.agent.as_deref().map(|id| self.agent(id)).transpose()?.flatten();
        let session = match &agent {
            Some(agent) => agent.session.as_deref(),
            None => origin.session.as_deref(),
        };
        let session = session.and_then(|id| self.state().snapshot.session(id).cloned());
        // One that was asked for by name wins.
        let project = match (&origin.project, &agent, &session) {
            (None, Some(agent), _) => agent.project,
            (None, None, Some(session)) => session.project,
            (name, ..) => self.resolve(&origin.directory, name.as_deref())?.0.id,
        };
        Ok(Caller { project, agent, session })
    }

    pub(crate) fn add_note(&self, origin: &Origin, note: NewNote) -> Result<Note> {
        let title = note.title.trim();
        ensure!(!title.is_empty(), "a note needs a title");
        ensure!(!title.contains(['\n', '\r']), "the title must be a single line: put the rest in the body");
        let length = title.chars().count();
        ensure!(
            length <= NOTE_TITLE_MAX,
            "the title has {length} characters, at most {NOTE_TITLE_MAX}: put the detail in the body"
        );
        let Caller { project, agent, session } = self.caller(origin)?;
        let author = match (&agent, &session) {
            (Some(agent), _) => format!("{} ({})", agent.role, agent.backend),
            (None, Some(session)) => session.label().to_owned(),
            (None, None) => "user".to_owned(),
        };
        let note = self.store.add_note(Note {
            id: 0,
            project,
            session: session.map(|s| s.id),
            agent: agent.map(|a| a.id),
            author,
            kind: note.kind,
            title: title.to_owned(),
            body: note.body.trim_end().to_owned(),
            at: now(),
        })?;
        let data = json!({"id": note.id, "kind": note.kind, "author": note.author, "title": note.title});
        self.record(project, note.session.as_deref(), "note", data);
        Ok(note)
    }

    pub(crate) fn notes(&self, origin: &Origin) -> Result<Vec<Note>> {
        self.store.notes(self.caller(origin)?.project, NOTES)
    }
}
