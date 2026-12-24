//! `bcode workflow approve`: what is committed, and how it ends.

use std::io::{self, IsTerminal};
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use anyhow::{Context, Result, bail, ensure};
use bc_client::{Client, Update};
use bc_proto::{
    Before, Change, ChangedFile, Event, FinishKind, Flow, RepoChanges, RepoCommit, Request, Snapshot, Stage,
};

use super::{Chosen, Wanted, choose, report};
use crate::args;
use crate::input::{origin, value, word};
use crate::output::{confirm, print_text, say};

/// What the user wants to be different from what is proposed.
#[derive(Default)]
struct Changes {
    message: Option<String>,
    repos: Vec<String>,
    leave_out: Vec<String>,
    include_before: bool,
}

pub fn approve(args::Approve { session, options }: args::Approve, project: Option<String>) -> Result<()> {
    let args::ApproveOptions { message, repos, leave_out, include_before, yes } = options;
    let Chosen { mut client, snapshot, flow, name } = choose(session, project, Wanted::Approval)?;
    let message = message.map(value).transpose()?;
    let changes = Changes { message, repos, leave_out, include_before };
    let commits = if does_commit(&snapshot, &flow) {
        plan(&flow, &changes)?
    } else {
        ensure!(
            changes.message.is_none() && changes.repos.is_empty() && changes.leave_out.is_empty(),
            "{}",
            match &flow.plan {
                Some(_) => "the plan does not commit",
                None => "the project does not commit; change it with `bcode config set commit on`",
            }
        );
        vec![]
    };
    print_text(&describe(&flow, &commits))?;
    if !yes {
        ensure!(io::stdin().is_terminal(), "pass --yes to approve this");
        let question = if commits.is_empty() { "Go on without committing?" } else { "Commit this?" };
        if !confirm(question, false)? {
            return Ok(());
        }
    }
    let events = follow(&flow.id)?;
    let request = Request::Approve {
        origin: origin(None)?,
        flow: flow.id.clone(),
        revision: flow.revision,
        commits: commits.clone(),
    };
    client.request(&request)?;
    say(&format!("approved the work of {name}"));
    finish(&events, &flow, &commits)
}

/// Whether an approval commits: a plan says it for its stages.
fn does_commit(snapshot: &Snapshot, flow: &Flow) -> bool {
    match &flow.plan {
        Some(work) => snapshot.plan(&work.plan).is_none_or(|plan| plan.spec.has(FinishKind::Commit)),
        None => snapshot.project(flow.project).is_none_or(|project| project.config.commit),
    }
}

/// The repositories with these names, or all the ones with changes.
pub fn select<'a>(flow: &'a Flow, names: &[String]) -> Result<Vec<&'a RepoChanges>> {
    let find = |name: &String| {
        flow.repos.iter().find(|r| r.name == *name || r.root == Path::new(name)).with_context(|| {
            let names: Vec<_> = flow.repos.iter().map(|r| &*r.name).collect();
            format!(
                "there are no changes in a repository \"{name}\"; the ones with changes are {}",
                names.join(", ")
            )
        })
    };
    if names.is_empty() {
        return Ok(flow.repos.iter().filter(|r| !r.files.is_empty() || r.more_files > 0).collect());
    }
    let mut repos: Vec<&RepoChanges> = names.iter().map(find).collect::<Result<_>>()?;
    let mut seen = vec![];
    repos.retain(|repo| !seen.contains(&&repo.root) && (seen.push(&repo.root), true).1);
    Ok(repos)
}

/// What to commit in each repository. The ones where nothing is left are not
/// there.
fn plan(flow: &Flow, changes: &Changes) -> Result<Vec<RepoCommit>> {
    let mut repos = select(flow, &changes.repos)?;
    repos.retain(|repo| repo.commit.is_none());
    let shown = |path: &String| repos.iter().any(|r| r.files.iter().any(|f| f.path == *path));
    if let Some(path) = changes.leave_out.iter().find(|path| !shown(path)) {
        bail!("{path} is not one of the changed files that `bcode workflow status {}` shows", word(&flow.id));
    }
    let mut commits = vec![];
    for repo in repos {
        // They go first: if the last one that is known is one of them, there
        // may be more that nobody has seen.
        let unseen = repo.more_files > 0 && repo.files.last().is_none_or(|f| f.before == Before::Yes);
        ensure!(
            !unseen || changes.include_before,
            "{} has too many files from before the task to leave them out; commit or stash them yourself, or pass --include-before",
            repo.name
        );
        let out = |file: &&ChangedFile| {
            (file.before == Before::Yes && !changes.include_before) || changes.leave_out.contains(&file.path)
        };
        let leave_out: Vec<_> = repo.files.iter().filter(out).map(|f| f.path.clone()).collect();
        if leave_out.len() == repo.files.len() && repo.more_files == 0 {
            continue;
        }
        let message = changes.message.as_ref().unwrap_or(&repo.message).trim().to_owned();
        ensure!(!message.is_empty(), "there is no commit message for {}; give it with --message", repo.name);
        commits.push(RepoCommit { root: repo.root.clone(), message, leave_out });
    }
    Ok(commits)
}

fn describe(flow: &Flow, commits: &[RepoCommit]) -> String {
    let mut out = String::new();
    for repo in &flow.repos {
        match commits.iter().find(|c| c.root == repo.root) {
            Some(commit) => {
                report::repo(&mut out, repo, &commit.message, |file| commit.leave_out.contains(&file.path));
            }
            None if repo.commit.is_some() => {}
            None => out.push_str(&format!("{}: nothing is committed\n", repo.name)),
        }
    }
    if out.is_empty() {
        out.push_str("nothing is committed\n");
    }
    report::dismissed(&mut out, flow);
    out
}

/// The states of the flow of a session from now on. None when it is over.
fn follow(session: &str) -> Result<Receiver<Option<Flow>>> {
    let (tx, events) = channel();
    let (client, session) = (Client::connect()?, session.to_owned());
    thread::spawn(move || {
        // If it fails, the receiver notices.
        let _ = client.subscribe(|update| {
            let flow = match update {
                Update::Snapshot(snapshot) => snapshot.flow(&session).cloned(),
                Update::Event(Event { change: Change::Flow(flow), .. }) if flow.id == session => Some(*flow),
                Update::Event(Event { change: Change::FlowClosed(id), .. }) if id == session => None,
                _ => return true,
            };
            tx.send(flow).is_ok()
        });
    });
    // So that nothing that comes after is missed.
    events.recv().context("lost the connection to the core")?;
    Ok(events)
}

/// Waits for the commits and says how they went.
fn finish(events: &Receiver<Option<Flow>>, approved: &Flow, commits: &[RepoCommit]) -> Result<()> {
    let mut made = vec![];
    let back = loop {
        let flow = events
            .recv()
            .context("lost the connection to the core before the end; see `bcode workflow status`")?;
        let Some(flow) = flow else { break None };
        // The next task has none.
        let now = made_by(&flow, commits);
        if !now.is_empty() {
            made = now;
        }
        match flow.stage {
            Stage::Committing => {}
            Stage::Approval if flow.revision == approved.revision => {}
            Stage::Approval => break Some(flow),
            _ => break None,
        }
    };
    if !made.is_empty() {
        print_text(&made.join("\n"))?;
    }
    match back {
        Some(flow) => bail!(
            "not all was committed: {}",
            flow.reason.as_deref().unwrap_or("it waits for approval again; see `bcode workflow status`")
        ),
        None if made.is_empty() => print_text("approved"),
        None => Ok(()),
    }
}

/// A line for each commit that already exists.
fn made_by(flow: &Flow, commits: &[RepoCommit]) -> Vec<String> {
    let line = |wanted: &RepoCommit| {
        let repo = flow.repos.iter().find(|r| r.root == wanted.root)?;
        let title = wanted.message.lines().next().unwrap_or_default();
        Some(format!("{}: {} {title}", repo.name, report::short(repo.commit.as_ref()?)))
    };
    commits.iter().filter_map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::super::report::tests::{changes, file, flow};
    use super::*;

    /// A repository with a file from before, another that is only of the task
    /// and one that is both; and a repository with one from before.
    fn two() -> Flow {
        let api = vec![file("old", Before::Yes), file("both", Before::Partly), file("new", Before::No)];
        flow(vec![changes("api", api), changes("web", vec![file("old", Before::Yes)])])
    }

    fn planned(flow: &Flow, changes: Changes) -> Vec<(String, String, Vec<String>)> {
        let commits = plan(flow, &changes).unwrap();
        commits.into_iter().map(|c| (c.root.display().to_string(), c.message, c.leave_out)).collect()
    }

    fn commit(name: &str, message: &str, leave_out: &[&str]) -> (String, String, Vec<String>) {
        (format!("/none/{name}"), message.into(), leave_out.iter().map(|p| p.to_string()).collect())
    }

    const MESSAGE: &str = "fix: x\n\nBecause";

    #[test]
    fn what_is_from_before_the_task_is_left_out() {
        assert_eq!(planned(&two(), Changes::default()), [commit("api", MESSAGE, &["old"])]);
        let all = Changes { include_before: true, ..Default::default() };
        assert_eq!(planned(&two(), all), [commit("api", MESSAGE, &[]), commit("web", MESSAGE, &[])]);
    }

    #[test]
    fn the_user_chooses_the_message_the_repositories_and_the_files() {
        let mine = Changes {
            message: Some("mine\n".into()),
            leave_out: vec!["new".into()],
            include_before: true,
            ..Default::default()
        };
        assert_eq!(planned(&two(), mine), [commit("api", "mine", &["new"]), commit("web", "mine", &[])]);
        let web = Changes { repos: vec!["web".into(); 2], include_before: true, ..Default::default() };
        assert_eq!(planned(&two(), web), [commit("web", MESSAGE, &[])]);
        let nothing = Changes { leave_out: vec!["new".into(), "both".into()], ..Default::default() };
        assert_eq!(planned(&two(), nothing), []);
    }

    #[test]
    fn a_repository_with_its_commit_is_not_committed_again() {
        let mut flow = two();
        flow.repos[0].commit = Some("1a2b3c4d5e".into());
        assert_eq!(planned(&flow, Changes::default()), []);
        let sent = RepoCommit { root: "/none/api".into(), message: MESSAGE.into(), leave_out: vec![] };
        assert_eq!(made_by(&flow, &[sent]), ["api: 1a2b3c4 fix: x"]);
    }

    #[test]
    fn mistakes_are_not_sent() {
        let error = |flow: &Flow, changes| plan(flow, &changes).unwrap_err().to_string();
        let nope = || vec!["nope".to_owned()];
        let repos = error(&two(), Changes { repos: nope(), ..Default::default() });
        assert!(repos.contains("\"nope\"") && repos.ends_with("api, web"), "{repos}");
        let files = error(&two(), Changes { leave_out: nope(), ..Default::default() });
        assert!(files.starts_with("nope is not one of the changed files"), "{files}");
        let mut flow = two();
        flow.repos[0].message.clear();
        assert!(error(&flow, Changes::default()).contains("no commit message for api"));
        flow.repos[1].more_files = 1;
        flow.repos.remove(0);
        assert!(error(&flow, Changes::default()).contains("too many files from before"));
    }

    #[test]
    fn says_what_is_going_to_be_committed() {
        let flow = two();
        let commits = plan(&flow, &Changes::default()).unwrap();
        let expected = "\
api on main: 2 files
  M +8 -2      both  (also changed before the task)
  M +8 -2      new
  Left out:
    M +8 -2      old  (from before the task)
  Message:
    fix: x

    Because
web: nothing is committed
";
        assert_eq!(describe(&flow, &commits), expected);
        assert_eq!(describe(&Flow { repos: vec![], ..flow }, &[]), "nothing is committed\n");
    }
}
