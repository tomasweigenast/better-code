//! What agents ask the user, and the notes that they leave.

use anyhow::{Context, Result, bail};
use bc_proto::{Note, NoteKind, ProjectId, Question, QuestionId, now};
use rusqlite::{OptionalExtension, Params, params};

use crate::{Store, json, removed};

/// Notes that are read together take at most this many bytes.
const NOTES_MAX: usize = 8 << 20;

/// What became of a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Answered(String),
    /// Nobody will answer it.
    Dismissed,
}

impl Store {
    /// Saves it and gives it its id.
    pub fn add_question(&self, question: Question) -> Result<Question> {
        let q = &question;
        let choices = q.choices.as_ref().map(serde_json::to_string).transpose()?;
        let conn = self.conn.lock();
        let added = conn.execute(
            "INSERT INTO questions (project, session, agent, text, choices, asked_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![q.project, q.session, q.agent, q.text, choices, q.asked_at],
        );
        match added {
            Err(e) if removed(&e) => bail!("cannot save the question: its project was removed"),
            added => added.context("cannot save the question")?,
        };
        Ok(Question { id: conn.last_insert_rowid(), ..question })
    }

    /// Those that wait for an answer, oldest first.
    pub fn pending_questions(&self) -> Result<Vec<Question>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(
            "SELECT id, project, session, agent, text, choices, asked_at FROM questions
             WHERE closed_at IS NULL ORDER BY id",
        )?;
        let mut rows = query.query([])?;
        let mut questions = vec![];
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            let choices: Option<String> = r.get(5)?;
            questions.push(Question {
                id,
                project: r.get(1)?,
                session: r.get(2)?,
                agent: r.get(3)?,
                text: r.get(4)?,
                choices: choices
                    .map(|c| json(&c))
                    .transpose()
                    .with_context(|| format!("question q{id} is damaged"))?,
                asked_at: r.get(6)?,
            });
        }
        Ok(questions)
    }

    /// Without an answer, it is dismissed. Does nothing if it was closed.
    pub fn close_question(&self, id: QuestionId, answer: Option<&str>) -> Result<()> {
        self.conn.lock().execute(
            "UPDATE questions SET answer = ?2, closed_at = ?3 WHERE id = ?1 AND closed_at IS NULL",
            params![id, answer, now()],
        )?;
        Ok(())
    }

    /// None if there is no such question.
    pub fn question_outcome(&self, id: QuestionId) -> Result<Option<Outcome>> {
        let conn = self.conn.lock();
        let sql = "SELECT answer, closed_at IS NULL FROM questions WHERE id = ?1";
        let outcome = conn.query_row(sql, [id], |r| {
            Ok(match (r.get(0)?, r.get(1)?) {
                (Some(answer), _) => Outcome::Answered(answer),
                (None, true) => Outcome::Pending,
                (None, false) => Outcome::Dismissed,
            })
        });
        Ok(outcome.optional()?)
    }

    /// Saves it and gives it its id.
    pub fn add_note(&self, note: Note) -> Result<Note> {
        let n = &note;
        let conn = self.conn.lock();
        let added = conn.execute(
            "INSERT INTO notes (project, session, agent, author, kind, title, body, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![n.project, n.session, n.agent, n.author, kind_name(n.kind), n.title, n.body, n.at],
        );
        match added {
            Err(e) if removed(&e) => bail!("cannot save the note: its project was removed"),
            added => added.context("cannot save the note")?,
        };
        Ok(Note { id: conn.last_insert_rowid(), ..note })
    }

    /// The last ones of a project, oldest first: `limit`, or fewer if they are
    /// very long.
    pub fn notes(&self, project: ProjectId, limit: usize) -> Result<Vec<Note>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.read_notes("project = ?1 ORDER BY id DESC LIMIT ?2", params![project, limit])
    }

    /// All the ones of an agent, oldest first.
    pub fn agent_notes(&self, agent: &str) -> Result<Vec<Note>> {
        self.read_notes("agent = ?1 ORDER BY id DESC", params![agent])
    }

    /// Newest first in the query, so that the oldest are the ones left out.
    fn read_notes(&self, which: &str, params: impl Params) -> Result<Vec<Note>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare_cached(&format!(
            "SELECT id, project, session, agent, author, kind, title, body, at FROM notes WHERE {which}"
        ))?;
        let mut rows = query.query(params)?;
        let (mut notes, mut size) = (vec![], 0);
        while let Some(r) = rows.next()? {
            let (id, kind): (_, String) = (r.get(0)?, r.get(5)?);
            let note = Note {
                id,
                project: r.get(1)?,
                session: r.get(2)?,
                agent: r.get(3)?,
                author: r.get(4)?,
                kind: read_kind(&kind).with_context(|| format!("note n{id} has an unknown kind: {kind}"))?,
                title: r.get(6)?,
                body: r.get(7)?,
                at: r.get(8)?,
            };
            size += note.body.len();
            if size > NOTES_MAX && !notes.is_empty() {
                break;
            }
            notes.push(note);
        }
        notes.reverse();
        Ok(notes)
    }
}

const KINDS: [(NoteKind, &str); 6] = [
    (NoteKind::Info, "info"),
    (NoteKind::Risk, "risk"),
    (NoteKind::Nit, "nit"),
    (NoteKind::Handoff, "handoff"),
    (NoteKind::ResultOk, "result_ok"),
    (NoteKind::ResultFail, "result_fail"),
];

fn kind_name(kind: NoteKind) -> &'static str {
    KINDS.iter().find(|(k, _)| *k == kind).map_or("info", |(_, name)| name)
}

fn read_kind(name: &str) -> Option<NoteKind> {
    KINDS.iter().find(|(_, n)| *n == name).map(|(kind, _)| *kind)
}
