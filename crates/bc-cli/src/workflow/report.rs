//! How a flow is told.

use bc_proto::{
    Before, ChangedFile, Check, CheckState, FileChange, Flow, NoteKind, RepoChanges, Snapshot, Stage, Trace,
    TracePlace, now,
};

use crate::notes::kind_name;
use crate::output::age;
use crate::sessions;

/// Of what a check did not do.
const LISTED: usize = 10;

/// The session of a flow, or the stage of a plan.
pub fn name(snapshot: &Snapshot, flow: &Flow) -> String {
    snapshot.session(&flow.id).map_or_else(|| flow.id.clone(), sessions::title)
}

/// What the session is doing.
pub fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "working",
        Stage::Fixing => "correcting what was found",
        Stage::Continuing => "talking with the user after having finished",
        Stage::Stopped => "stopped without having finished",
        Stage::AskChecks => "changed after having finished",
        Stage::Checking => "checking",
        Stage::Drafting => "writing the commit messages",
        Stage::Approval => "waiting for approval",
        Stage::Committing => "committing",
        Stage::Clearing => "clearing its conversation",
    }
}

/// Where it is, and the task.
pub fn head(snapshot: &Snapshot, flow: &Flow) -> String {
    let (name, stage, time) = (name(snapshot, flow), stage(flow.stage), age(now() - flow.since));
    let mut out = format!("{name}: {stage}, round {}/{}, {time}\n", flow.round, flow.max_rounds);
    field(&mut out, "Task", flow.task.as_deref().unwrap_or("check what already changed"));
    out
}

/// All that is known of it.
pub fn whole(snapshot: &Snapshot, flow: &Flow) -> String {
    let mut out = head(snapshot, flow);
    if let Some(summary) = &flow.summary {
        field(&mut out, "Done", summary);
    }
    if let Some(reason) = &flow.reason {
        field(&mut out, "Why", reason);
    }
    if matches!(flow.stage, Stage::Stopped | Stage::AskChecks) {
        field(&mut out, "Next", &after_stop(flow));
    }
    if !flow.checks.is_empty() {
        out.push_str("Checks:\n");
        flow.checks.iter().for_each(|c| check(&mut out, c));
    }
    dismissed(&mut out, flow);
    for changes in &flow.repos {
        out.push('\n');
        repo(&mut out, changes, &changes.message, |_| false);
    }
    out
}

/// The risks that whoever did the work says are not real, and why.
pub fn dismissed(out: &mut String, flow: &Flow) {
    if !flow.dismissed.is_empty() {
        out.push_str("Dismissed by the agent:\n");
    }
    for risk in &flow.dismissed {
        field(out, &format!("  {}", risk.id), &risk.title);
        field(out, "    Why", &risk.reason);
    }
}

/// What to do with one that stopped without having finished.
pub fn after_stop(flow: &Flow) -> String {
    // Without a session, a command does not choose the stage of a plan.
    let id = flow.plan.as_ref().map(|_| format!(" {}", flow.id)).unwrap_or_default();
    let agent = match flow.stage {
        Stage::AskChecks => format!("`bcode workflow check{id} --agent` to let the agent decide, "),
        _ => String::new(),
    };
    format!("`bcode workflow check{id}`, {agent}`bcode workflow skip{id}`, or talk to the session")
}

/// A text with a title. Its other lines go under the first one.
pub fn field(out: &mut String, title: &str, text: &str) {
    let text = text.trim().replace('\n', &format!("\n{}", " ".repeat(title.len() + 2)));
    out.push_str(&format!("{title}: {text}\n"));
}

fn check(out: &mut String, check: &Check) {
    let state = match check.state {
        CheckState::Pending => "pending",
        CheckState::Running => "running",
        CheckState::Passed => "passed",
        CheckState::Failed => "failed",
        CheckState::Error => "error",
    };
    out.push_str(&format!("  {state:<7}  {}", check.name));
    if let Some(summary) = &check.summary {
        out.push_str(&format!(": {}", summary.trim()));
    }
    out.push('\n');
    for note in &check.findings {
        let more = if note.body.is_empty() { "" } else { " [+]" };
        // The verdicts are not among them.
        let kind = if note.kind == NoteKind::Info { "note" } else { kind_name(note.kind) };
        out.push_str(&format!("           - n{} {kind}: {}{more}\n", note.id, note.title));
    }
    for (what, lines) in [("Did not look at", &check.unread), ("Was not allowed to do", &check.denied)] {
        if !lines.is_empty() {
            out.push_str(&format!("           {what}:\n"));
            lines.iter().take(LISTED).for_each(|line| out.push_str(&format!("             {line}\n")));
        }
        if lines.len() > LISTED {
            out.push_str(&format!("             and {} more\n", lines.len() - LISTED));
        }
    }
}

/// The changes in a repository, with the message of their commit. The files
/// that are `left_out` are said apart.
pub fn repo(out: &mut String, repo: &RepoChanges, message: &str, left_out: impl Fn(&ChangedFile) -> bool) {
    let branch = repo.branch.as_ref().map_or("without a branch".into(), |branch| format!("on {branch}"));
    let (out_files, files): (Vec<_>, Vec<_>) = repo.files.iter().partition(|file| left_out(file));
    let count = files.len() + repo.more_files;
    let s = if count == 1 { "" } else { "s" };
    out.push_str(&format!("{} {branch}: {count} file{s}\n", repo.name));
    if let Some(commit) = &repo.commit {
        out.push_str(&format!("  Committed: {}\n", short(commit)));
    }
    files.iter().for_each(|file| out.push_str(&file_line(file)));
    if repo.more_files > 0 {
        out.push_str(&format!("  and {} more\n", repo.more_files));
    }
    if !out_files.is_empty() {
        out.push_str("  Left out:\n");
        out_files.iter().for_each(|file| out.push_str(&format!("  {}", file_line(file))));
    }
    if !repo.made.is_empty() {
        out.push_str("  Commits made meanwhile:\n");
        repo.made.iter().for_each(|title| out.push_str(&format!("    {title}\n")));
    }
    for trace in &repo.traces {
        out.push_str(&format!("  Trace of better-code or an AI in {}\n", trace_line(trace)));
    }
    if !message.trim().is_empty() {
        out.push_str("  Message:\n");
        for line in message.trim().lines() {
            out.push_str(format!("    {line}").trim_end());
            out.push('\n');
        }
    }
}

pub fn file_line(file: &ChangedFile) -> String {
    let change = match file.change {
        FileChange::Added => 'A',
        FileChange::Modified => 'M',
        FileChange::Deleted => 'D',
    };
    let lines = file.lines.map_or("not text".into(), |n| format!("+{} -{}", n.added, n.removed));
    let before = match file.before {
        Before::No => "",
        Before::Partly => "  (also changed before the task)",
        Before::Yes => "  (from before the task)",
    };
    format!("  {change} {lines:<10} {}{before}\n", file.path)
}

fn trace_line(trace: &Trace) -> String {
    let place = match &trace.place {
        TracePlace::Message => "the message",
        TracePlace::Branch => "the name of the branch",
        TracePlace::File(path) => path,
    };
    format!("{place}: {}", trace.text.trim())
}

/// A commit as git shortens it.
pub fn short(commit: &str) -> String {
    commit.chars().take(7).collect()
}

#[cfg(test)]
pub mod tests {
    use bc_proto::{Dismissed, LineCount, Note};

    use super::*;

    pub fn file(path: &str, before: Before) -> ChangedFile {
        let lines = Some(LineCount { added: 8, removed: 2 });
        ChangedFile { path: path.into(), change: FileChange::Modified, lines, before }
    }

    pub fn changes(name: &str, files: Vec<ChangedFile>) -> RepoChanges {
        RepoChanges {
            root: format!("/none/{name}").into(),
            name: name.into(),
            branch: Some("main".into()),
            message: "fix: x\n\nBecause".into(),
            files,
            more_files: 0,
            made: vec![],
            traces: vec![],
            commit: None,
        }
    }

    pub fn flow(repos: Vec<RepoChanges>) -> Flow {
        Flow {
            id: "k3f9".into(),
            session: Some("k3f9".into()),
            agent: None,
            plan: None,
            project: 1,
            task: Some("Fix the login\nand the logout".into()),
            stage: Stage::Approval,
            revision: 5,
            since: now(),
            summary: None,
            review: None,
            round: 1,
            max_rounds: 2,
            checks: vec![],
            dismissed: vec![],
            reason: None,
            repos,
        }
    }

    #[test]
    fn tells_all_of_a_flow() {
        let note = Note {
            id: 12,
            project: 1,
            session: None,
            agent: None,
            author: "review (claude)".into(),
            kind: NoteKind::Risk,
            title: "a.rs:3 unwrap".into(),
            body: "x".into(),
            at: 0,
        };
        let check = |name: &str, state, summary: Option<&str>, findings| Check {
            name: name.into(),
            group: 0,
            agent: None,
            state,
            summary: summary.map(Into::into),
            findings,
            unread: vec![],
            denied: vec![],
        };
        let files = (0..12).map(|n| format!("api/{n}.rs")).collect();
        let tests = Check {
            unread: files,
            denied: vec!["Bash: make".into()],
            ..check("tests", CheckState::Pending, None, vec![])
        };
        let logo = ChangedFile { lines: None, change: FileChange::Added, ..file("logo.png", Before::No) };
        let api = RepoChanges {
            more_files: 3,
            made: vec!["wip".into()],
            traces: vec![Trace { place: TracePlace::Branch, text: "claude/x".into() }],
            ..changes("api", vec![file("notes.txt", Before::Yes), file("a.rs", Before::Partly), logo])
        };
        let web = RepoChanges { branch: None, message: "".into(), ..changes("web", vec![]) };
        let flow = Flow {
            summary: Some("It checks the token".into()),
            reason: Some("a check failed".into()),
            dismissed: vec![Dismissed {
                id: "R1a2b3c".into(),
                title: "b.rs:7 it leaks".into(),
                reason: "c.rs:9 frees it,\nalways".into(),
            }],
            checks: vec![check("review", CheckState::Failed, Some("1 risk"), vec![note]), tests],
            ..flow(vec![api, web])
        };
        let expected = "\
k3f9: waiting for approval, round 1/2, 0s
Task: Fix the login
      and the logout
Done: It checks the token
Why: a check failed
Checks:
  failed   review: 1 risk
           - n12 risk: a.rs:3 unwrap [+]
  pending  tests
           Did not look at:
             api/0.rs
             api/1.rs
             api/2.rs
             api/3.rs
             api/4.rs
             api/5.rs
             api/6.rs
             api/7.rs
             api/8.rs
             api/9.rs
             and 2 more
           Was not allowed to do:
             Bash: make
Dismissed by the agent:
  R1a2b3c: b.rs:7 it leaks
    Why: c.rs:9 frees it,
         always

api on main: 6 files
  M +8 -2      notes.txt  (from before the task)
  M +8 -2      a.rs  (also changed before the task)
  A not text   logo.png
  and 3 more
  Commits made meanwhile:
    wip
  Trace of better-code or an AI in the name of the branch: claude/x
  Message:
    fix: x

    Because

web without a branch: 0 files
";
        assert_eq!(whole(&Snapshot::default(), &flow), expected);
    }

    #[test]
    fn says_what_can_be_done_with_a_stopped_one() {
        let flow = Flow { stage: Stage::Stopped, task: None, ..flow(vec![]) };
        let text = whole(&Snapshot::default(), &flow);
        assert!(text.contains("Task: check what already changed\n") && text.contains("bcode workflow skip"));
    }
}
