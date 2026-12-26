//! The commands about sessions.

use std::io::Read;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use bc_client::Client;
use bc_proto::{
    Activity, Place, Reply, Request, Session, SessionKind, SessionStatus, Snapshot, StartSession, now,
};

use crate::args;
use crate::attach;
use crate::output::{Cell, Style, age, interactive, print, print_json, print_table, terminal_size};
use crate::projects::{self, snapshot};

pub fn run(args: args::Run) -> Result<ExitCode> {
    let directory = projects::directory(&args.dir)?;
    let mut client = Client::connect_or_start()?;
    let place = match args.project {
        Some(project) => {
            let mut resolve = |project| {
                client.request(&Request::Resolve { directory: directory.clone(), project }).and_then(|r| {
                    match r {
                        Reply::Resolved { folder, .. } => Ok(folder),
                        _ => bail!("unexpected reply"),
                    }
                })
            };
            let folder = resolve(Some(project))?;
            // By directory if that means the same folder, to start in it and
            // not at the top of the folder.
            match resolve(None) {
                Ok(closest) if closest == folder => Place::Directory(directory),
                _ => Place::Folder(folder),
            }
        }
        None => {
            let snapshot = snapshot(&mut client)?;
            let known =
                snapshot.projects.iter().flat_map(|p| &p.folders).any(|f| directory.starts_with(&f.path));
            if !known && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                projects::offer(&mut client, &directory)?;
            }
            // If it still is in none, the core explains what to do.
            Place::Directory(directory)
        }
    };
    let kind = if args.shell { SessionKind::Shell } else { SessionKind::Claude };
    let size = terminal_size().unwrap_or_default();
    let start = StartSession { place, kind, name: args.name, args: args.args, size, beside: None };
    let reply = client.request(&Request::StartSession(start))?;
    follow(reply, args.detach)
}

pub fn resume(session: &str, detach: bool) -> Result<ExitCode> {
    let (mut client, session) = find_session(session)?;
    let size = terminal_size().unwrap_or_default();
    let reply = client.request(&Request::Resume { session, size })?;
    follow(reply, detach)
}

/// Prints the id of a session that just started and shows it.
fn follow(started: Reply, detach: bool) -> Result<ExitCode> {
    let Reply::Session(session) = started else { bail!("unexpected reply") };
    print(&format!("{}\n", session.id))?;
    if detach || !interactive() {
        return Ok(ExitCode::SUCCESS);
    }
    attach::attach(&session.id)
}

pub fn attach(session: &str) -> Result<ExitCode> {
    let (_, session) = find_session(session)?;
    // It would show itself showing itself, and so on.
    ensure!(crate::hook::session().as_ref() != Some(&session), "this terminal is session {session}");
    attach::attach(&session)
}

pub fn send(session: &str, mut text: String, submit: bool) -> Result<()> {
    let (mut client, session) = find_session(session)?;
    if text == "-" {
        text.clear();
        std::io::stdin().read_to_string(&mut text).context("reading the text")?;
        // The one that `echo` and editors add.
        if text.ends_with('\n') {
            text.pop();
        }
    }
    client.request(&Request::Send { session, text, submit })?;
    Ok(())
}

pub fn read(session: &str, history: usize) -> Result<()> {
    let (mut client, session) = find_session(session)?;
    let Reply::Text(mut text) = client.request(&Request::ReadScreen { session, history })? else {
        bail!("unexpected reply")
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    print(&text)
}

pub fn kill(session: &str) -> Result<()> {
    let (mut client, session) = find_session(session)?;
    client.request(&Request::Kill { session })?;
    Ok(())
}

pub fn rename(session: &str, name: Option<String>) -> Result<()> {
    let (mut client, session) = find_session(session)?;
    client.request(&Request::RenameSession { session, name })?;
    Ok(())
}

pub fn rm(session: &str) -> Result<()> {
    let (mut client, session) = find_session(session)?;
    client.request(&Request::RemoveSession { session })?;
    Ok(())
}

pub fn ls(all: bool, json: bool) -> Result<()> {
    let mut snapshot = snapshot(&mut Client::connect_or_start()?)?;
    snapshot.sessions.retain(|s| all || s.running());
    if json {
        return print_json(&snapshot.sessions);
    }
    if snapshot.sessions.is_empty() {
        return print(if all { "no sessions\n" } else { "no running sessions\n" });
    }
    let rows = snapshot.sessions.iter().map(|s| row(&snapshot, s)).collect();
    print_table(["ID", "STATE", "PROJECT", "LABEL", "AGE", "TOOL"], rows)
}

fn row(snapshot: &Snapshot, session: &Session) -> [Cell; 6] {
    let (state, style) = match session.status {
        SessionStatus::Running => match session.live.state {
            Activity::Idle => ("idle".into(), Style::Plain),
            Activity::Working => ("working".into(), Style::Active),
            Activity::Compacting => ("compacting".into(), Style::Active),
            Activity::Permission => ("permission".into(), Style::Attention),
            Activity::Waiting if session.live.seen => ("idle".into(), Style::Plain),
            Activity::Waiting => ("waiting".into(), Style::Attention),
            Activity::Background => ("background".into(), Style::Active),
        },
        SessionStatus::Ended { code: 0 } => ("ended".into(), Style::Dim),
        SessionStatus::Ended { code } => (format!("ended ({code})"), Style::Dim),
        SessionStatus::Interrupted => ("interrupted".into(), Style::Dim),
    };
    let place = snapshot.project(session.project).map_or(String::new(), |project| {
        // The alias says nothing in a project of a single folder.
        let folder = project.folders.iter().find(|f| f.id == session.folder);
        match folder.filter(|_| project.folders.len() > 1) {
            Some(folder) => format!("{}/{}", project.name, folder.alias),
            None => project.name.clone(),
        }
    });
    [
        (&*session.id).into(),
        Cell::new(state, style),
        place.into(),
        session.label().into(),
        age(now() - session.started_at).into(),
        session.live.tool.as_deref().unwrap_or_default().into(),
    ]
}

fn find_session(wanted: &str) -> Result<(Client, String)> {
    let mut client = Client::connect_or_start()?;
    let id = find(&snapshot(&mut client)?.sessions, wanted)?.id.clone();
    Ok((client, id))
}

/// What to call a session in a message.
pub fn title(session: &Session) -> String {
    format!("{} ({})", session.id, session.label())
}

/// By id, exact name (of a running session first: names are reused), or the
/// start of an id.
pub fn find<'a>(sessions: &'a [Session], wanted: &str) -> Result<&'a Session> {
    ensure!(!wanted.is_empty(), "which session? See `bcode ls --all`");
    if let Some(session) = sessions.iter().find(|s| s.id == wanted) {
        return Ok(session);
    }
    let named: Vec<_> = sessions.iter().filter(|s| s.name.as_deref() == Some(wanted)).collect();
    let running: Vec<_> = named.iter().copied().filter(|s| s.running()).collect();
    let prefixed: Vec<_> = sessions.iter().filter(|s| s.id.starts_with(wanted)).collect();
    match [running, named, prefixed].into_iter().find(|found| !found.is_empty()).as_deref() {
        None => bail!("there is no session \"{wanted}\"; see `bcode ls --all`"),
        Some([session]) => Ok(session),
        Some(several) => {
            let ids: Vec<_> = several.iter().map(|s| &*s.id).collect();
            bail!("\"{wanted}\" can be any of the sessions {}; use the id", ids.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::Live;

    use super::*;

    fn session(id: &str, name: Option<&str>, running: bool) -> Session {
        Session {
            id: id.into(),
            project: 1,
            folder: 1,
            kind: SessionKind::Shell,
            name: name.map(Into::into),
            title: None,
            cwd: "/".into(),
            status: if running { SessionStatus::Running } else { SessionStatus::Ended { code: 0 } },
            claude_id: None,
            plan: None,
            usage: Default::default(),
            started_at: 0,
            ended_at: None,
            live: Live::default(),
        }
    }

    #[test]
    fn finds_sessions() {
        let sessions = [
            session("k3f9", Some("api"), false),
            session("k3a1", Some("api"), true),
            session("b2c4", Some("k3f9"), true),
            session("c111", Some("old"), false),
            session("c222", Some("old"), false),
            session("d333", Some("c1"), true),
        ];
        let id = |wanted| find(&sessions, wanted).map(|s| &*s.id).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(id("k3f9"), "k3f9", "an id wins over a name");
        assert_eq!(id("api"), "k3a1", "a running session wins over an ended one");
        assert_eq!(id("b"), "b2c4");
        assert_eq!(id("c1"), "d333", "a name wins over a prefix");
        let error = |wanted| find(&sessions, wanted).unwrap_err().to_string();
        assert_eq!(error("k3"), "\"k3\" can be any of the sessions k3f9, k3a1; use the id");
        assert_eq!(error("old"), "\"old\" can be any of the sessions c111, c222; use the id");
        assert_eq!(error("ap"), "there is no session \"ap\"; see `bcode ls --all`");
        assert!(error("").contains("which session"));
    }
}
