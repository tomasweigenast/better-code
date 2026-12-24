//! What agents tell each other, and who runs a `bcode` command.

use anyhow::{Result, ensure};
use bc_proto::{Agent, NOTE_TITLE_MAX, NewNote, Note, Origin, PlanRef, ProjectId, Session, now};
use serde_json::json;

use crate::Core;

/// Notes that are listed.
const NOTES: usize = 500;

/// Whoever runs a `bcode` command, as far as we know them.
pub(crate) struct Caller {
    pub project: ProjectId,
    pub agent: Option<Agent>,
    /// For an agent, the one that started it.
    pub session: Option<Session>,
    /// The part of a plan that it works for, or whose worktree it is in.
    pub plan: Option<PlanRef>,
}

impl Core {
    pub(crate) fn caller(&self, origin: &Origin) -> Result<Caller> {
        let agent = origin.agent.as_deref().map(|id| self.agent(id)).transpose()?.flatten();
        let session = match &agent {
            Some(agent) => agent.session.as_deref(),
            None => origin.session.as_deref(),
        };
        let session = session.and_then(|id| self.state().snapshot.session(id).cloned());
        let plan = match (&agent, &session) {
            (Some(agent), _) => agent.plan.clone(),
            (None, Some(session)) => session.plan.clone(),
            (None, None) => None,
        };
        let here = plan.or_else(|| self.plan_at(&origin.directory));
        let of_plan = here.as_ref().and_then(|here| Some(self.state().plans.get(&here.plan)?.plan.project));
        // One that was asked for by name wins.
        let project = match (&origin.project, &agent, &session, of_plan) {
            (None, Some(agent), ..) => agent.project,
            (None, None, Some(session), _) => session.project,
            (None, None, None, Some(project)) => project,
            (name, ..) => self.resolve(&origin.directory, name.as_deref())?.0.id,
        };
        let plan = here.filter(|_| of_plan == Some(project));
        Ok(Caller { project, agent, session, plan })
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
        let Caller { project, agent, session, plan } = self.caller(origin)?;
        let author = match (&agent, &session) {
            (Some(agent), _) => format!("{} ({})", agent.role, agent.backend),
            (None, Some(session)) => session.label().to_owned(),
            (None, None) => "user".to_owned(),
        };
        // Others see the notes of every stage.
        let stage = plan.filter(|_| agent.is_some() || session.is_some()).and_then(|plan| plan.stage);
        let author = stage.map_or(author.clone(), |stage| format!("{stage}: {author}"));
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
