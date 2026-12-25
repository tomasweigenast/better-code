//! The notes that agents leave for each other.

use anyhow::{Context, Result, bail, ensure};
use bc_client::call;
use bc_proto::{NOTE_TITLE_MAX, NewNote, Note, NoteKind, Reply, Request, now};

use crate::args::{self, Filter, Judgment, Kind, Verdict};
use crate::input::{origin, stdin, text};
use crate::output::{Cell, Style, age, print, print_json, print_table, print_text};

pub fn run(command: args::Note) -> Result<()> {
    match command {
        args::Note::Add { title, kind, body, project } => {
            let kind = match kind {
                Kind::Info => NoteKind::Info,
                Kind::Risk => NoteKind::Risk,
                Kind::Nit => NoteKind::Nit,
                Kind::Handoff => NoteKind::Handoff,
            };
            let body = match body {
                Some(body) if body == "-" => stdin()?,
                body => body.unwrap_or_default(),
            };
            add(kind, &title, body, project)
        }
        args::Note::Dismiss { risk, body } => {
            let reason = if body == "-" { stdin()? } else { body };
            ensure!(!reason.trim().is_empty(), "say why it is not a risk in --body");
            call(&Request::DismissRisk { origin: origin(None)?, risk: risk.clone(), reason })?;
            print(&format!("{risk} dismissed: the next review and the user see why\n"))
        }
        args::Note::Ls { kind, json, project } => ls(kind, json, project),
        args::Note::Get { note, project } => {
            let notes = notes(Request::Notes { origin: origin(project)? })?;
            let note = notes
                .iter()
                .find(|n| n.id == note)
                .with_context(|| format!("there is no note n{note} in this project; see `bcode note ls`"))?;
            print_text(&whole(note))
        }
    }
}

pub fn criterion(number: usize, verdict: Judgment, basis: &[String]) -> Result<()> {
    let basis = text(basis)?.trim().to_owned();
    let met = matches!(verdict, Judgment::Met);
    match call(&Request::Criterion { origin: origin(None)?, number, met, basis })? {
        Reply::Ok => print(&format!("criterion {number}: {}\n", if met { "met" } else { "not met" })),
        _ => bail!("unexpected reply"),
    }
}

pub fn result(verdict: Verdict, summary: &[String], project: Option<String>) -> Result<()> {
    let kind = match verdict {
        Verdict::Ok => NoteKind::ResultOk,
        Verdict::Fail => NoteKind::ResultFail,
    };
    add(kind, summary, String::new(), project)
}

fn add(kind: NoteKind, title: &[String], body: String, project: Option<String>) -> Result<()> {
    let title = text(title)?.trim().to_owned();
    ensure!(!title.is_empty(), "the note is empty; say what it is about");
    ensure!(!title.contains('\n'), "the title has several lines; leave one and put the rest in --body");
    let length = title.chars().count();
    ensure!(
        length <= NOTE_TITLE_MAX,
        "the title has {length} characters, more than {NOTE_TITLE_MAX}; shorten it and put the details in --body"
    );
    let note = NewNote { kind, title, body: body.trim().into() };
    let notes = notes(Request::AddNote { origin: origin(project)?, note })?;
    let [note] = &notes[..] else { bail!("unexpected reply") };
    print(&format!("n{}\n", note.id))
}

fn notes(request: Request) -> Result<Vec<Note>> {
    match call(&request)? {
        Reply::Notes(notes) => Ok(notes),
        _ => bail!("unexpected reply"),
    }
}

fn ls(kind: Option<Filter>, json: bool, project: Option<String>) -> Result<()> {
    let mut notes = notes(Request::Notes { origin: origin(project)? })?;
    notes.retain(|note| kind.is_none_or(|kind| matches(kind, note.kind)));
    if json {
        return print_json(&notes);
    }
    if notes.is_empty() {
        return print("no notes\n");
    }
    let rows = notes.iter().map(|note| {
        let style = match note.kind {
            NoteKind::Risk | NoteKind::ResultFail => Style::Attention,
            NoteKind::ResultOk => Style::Active,
            NoteKind::Info | NoteKind::Nit | NoteKind::Handoff => Style::Plain,
        };
        let more = if note.body.is_empty() { "" } else { " [+]" };
        [
            format!("n{}", note.id).into(),
            Cell::new(kind_name(note.kind), style),
            (&*note.author).into(),
            age(now() - note.at).into(),
            format!("{}{more}", note.title).into(),
        ]
    });
    print_table(["ID", "KIND", "FROM", "AGE", "TITLE"], rows.collect())
}

fn matches(filter: Filter, kind: NoteKind) -> bool {
    match filter {
        Filter::Info => kind == NoteKind::Info,
        Filter::Risk => kind == NoteKind::Risk,
        Filter::Nit => kind == NoteKind::Nit,
        Filter::Handoff => kind == NoteKind::Handoff,
        Filter::Result => matches!(kind, NoteKind::ResultOk | NoteKind::ResultFail),
    }
}

pub fn kind_name(kind: NoteKind) -> &'static str {
    match kind {
        NoteKind::Info => "info",
        NoteKind::Risk => "risk",
        NoteKind::Nit => "nit",
        NoteKind::Handoff => "handoff",
        NoteKind::ResultOk => "ok",
        NoteKind::ResultFail => "fail",
    }
}

fn whole(note: &Note) -> String {
    let ago = age(now() - note.at);
    let head = format!("n{} · {} · {} · {ago} ago", note.id, kind_name(note.kind), note.author);
    format!("{head}\n{}\n\n{}", note.title, note.body)
}
