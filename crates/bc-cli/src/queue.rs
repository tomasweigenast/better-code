//! `bcode queue`: the tasks that wait for a session.

use anyhow::{Context, Result, bail, ensure};
use bc_client::Client;
use bc_proto::{Reply, Request, Snapshot, Task, TaskId, now};

use crate::args::{self, QueueCommand};
use crate::input::{required, text};
use crate::output::{Cell, Style, age, print, print_json, print_table};
use crate::projects::{current, snapshot};
use crate::sessions;

pub fn run(args: args::Queue) -> Result<()> {
    match args.command {
        None => ls(args.list),
        Some(QueueCommand::Ls(list)) => ls(list),
        Some(QueueCommand::Add { text, session, project }) => add(&text, session, project),
        Some(QueueCommand::Edit { task, text, session, any }) => edit(task, &text, session, any),
        Some(QueueCommand::Move { task, position }) => {
            let (mut client, _) = find_all(&[task])?;
            client.request(&Request::MoveTask { task, to: position as usize - 1 })?;
            Ok(())
        }
        Some(QueueCommand::Rm { mut tasks }) => {
            tasks.sort_unstable();
            tasks.dedup();
            let (mut client, _) = find_all(&tasks)?;
            for task in tasks {
                client.request(&Request::RemoveTask { task })?;
            }
            Ok(())
        }
    }
}

fn ls(args::List { json, project }: args::List) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let project = current(&mut client, &snapshot, project)?;
    let tasks: Vec<_> = snapshot.tasks(project.id).collect();
    if json {
        return print_json(&tasks);
    }
    if tasks.is_empty() {
        return print("no tasks\n");
    }
    let rows = tasks.iter().zip(1..).map(|(task, position)| row(&snapshot, task, position)).collect();
    print_table(["#", "ID", "SESSION", "AGE", "TASK"], rows)
}

fn row(snapshot: &Snapshot, task: &Task, position: usize) -> [Cell; 5] {
    let session = task.session.as_deref().map(|id| snapshot.session(id).map_or(id, |s| s.label()));
    [
        position.to_string().into(),
        format!("t{}", task.id).into(),
        session.map_or(Cell::new("any", Style::Dim), Into::into),
        age(now() - task.created_at).into(),
        first_line(&task.text).into(),
    ]
}

/// The first line of a text, with a mark if there are more.
pub fn first_line(text: &str) -> String {
    let (line, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    format!("{}{}", line.trim_end(), if rest.is_empty() { "" } else { " [+]" })
}

fn add(words: &[String], session: Option<String>, project: Option<String>) -> Result<()> {
    let text = required(words, "the task is empty; say what to do")?;
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let session = session.map(|wanted| sessions::find(&snapshot.sessions, &wanted)).transpose()?;
    let project = match session {
        Some(session) if project.is_none() => session.project,
        _ => current(&mut client, &snapshot, project)?.id,
    };
    let session = session.map(|s| s.id.clone());
    let Reply::Task(task) = client.request(&Request::AddTask { project, text, session })? else {
        bail!("unexpected reply")
    };
    print(&format!("t{}\n", task.id))
}

fn edit(id: TaskId, words: &[String], session: Option<String>, any: bool) -> Result<()> {
    let new_text = match words {
        // Only then it may come without being announced.
        [] if session.is_none() && !any => {
            Some(required(words, "what changes? Give the new text, --session or --any")?)
        }
        [] => None,
        words => Some(text(words)?.trim().to_owned()),
    };
    ensure!(new_text.as_deref() != Some(""), "the task is empty; to remove it use `bcode queue rm t{id}`");
    let (mut client, snapshot) = find_all(&[id])?;
    let task = find(&snapshot, id)?;
    let session = match session {
        Some(wanted) => Some(sessions::find(&snapshot.sessions, &wanted)?.id.clone()),
        None => task.session.clone().filter(|_| !any),
    };
    let text = new_text.unwrap_or_else(|| task.text.clone());
    client.request(&Request::UpdateTask { task: id, text, session })?;
    Ok(())
}

/// Fails if any of the tasks is not there, before anything changes.
fn find_all(tasks: &[TaskId]) -> Result<(Client, Snapshot)> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    for task in tasks {
        find(&snapshot, *task)?;
    }
    Ok((client, snapshot))
}

fn find(snapshot: &Snapshot, id: TaskId) -> Result<&Task> {
    let task = snapshot.tasks.iter().find(|t| t.id == id);
    task.with_context(|| format!("there is no task t{id} in the queue; see `bcode queue ls`"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_texts_with_more_lines() {
        assert_eq!(first_line(" one \n"), "one");
        assert_eq!(first_line("one\r\n\ntwo"), "one [+]");
        assert_eq!(first_line(""), "");
    }
}
