//! What the user changes in an approval before deciding. The app and the
//! remote control share it, so that both commit the same.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use bc_proto::{Before, ChangedFile, Flow, RepoChanges, RepoCommit, Stage, Trace, TracePlace};

/// The changed files that a review did not open, by repository and path.
pub fn unread(flow: &Flow) -> HashSet<(PathBuf, String)> {
    let names: HashSet<&str> = flow.checks.iter().flat_map(|c| &c.unread).map(String::as_str).collect();
    let files = flow.repos.iter().flat_map(|repo| repo.files.iter().map(move |file| (repo, &file.path)));
    // With a single repository in the project, its name is not there.
    let is_unread = |repo: &RepoChanges, path: &str| {
        names.contains(path) || names.contains(&*format!("{}/{path}", repo.name))
    };
    let files = files.filter(|(repo, path)| !names.is_empty() && is_unread(repo, path));
    files.map(|(repo, path)| (repo.root.clone(), path.clone())).collect()
}

/// It outlives the revisions of the approval, and the tab that shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    task: Option<String>,
    revision: u64,
    repos: HashMap<PathBuf, RepoDraft>,
    /// What the session should do differently.
    pub feedback: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct RepoDraft {
    message: String,
    /// The proposal that `message` started from.
    proposed: String,
    /// The user wants nothing of it.
    skipped: bool,
    /// Whether to commit each file on which the user decided.
    files: HashMap<String, bool>,
}

impl RepoDraft {
    fn has(&self, file: &ChangedFile) -> bool {
        self.files.get(&file.path).copied().unwrap_or(file.before != Before::Yes)
    }
}

impl Draft {
    /// Whether what was written is worth keeping: the work of a flow comes
    /// back to its approval until it is committed.
    pub fn is_over(flow: &Flow) -> bool {
        matches!(flow.stage, Stage::Working | Stage::Clearing)
    }

    /// Follows a new revision. A proposed message replaces the one before
    /// only if the user had not changed it.
    pub fn update(&mut self, flow: &Flow) {
        if self.task != flow.task || flow.revision < self.revision {
            *self = Self { task: flow.task.clone(), ..Self::default() };
        }
        self.revision = flow.revision;
        for repo in &flow.repos {
            let draft = self.repos.entry(repo.root.clone()).or_default();
            if draft.message == draft.proposed || draft.message == repo.message {
                draft.message.clone_from(&repo.message);
                draft.proposed.clone_from(&repo.message);
            }
        }
    }

    pub fn message(&self, root: &Path) -> &str {
        self.repos.get(root).map_or("", |repo| &repo.message)
    }

    pub fn set_message(&mut self, root: &Path, message: String) {
        self.repos.entry(root.to_owned()).or_default().message = message;
    }

    /// Whether another message was proposed after the user changed the one
    /// before.
    pub fn has_newer(&self, repo: &RepoChanges) -> bool {
        self.repos.get(&repo.root).is_some_and(|d| d.proposed != repo.message && d.message != repo.message)
    }

    pub fn use_proposed(&mut self, repo: &RepoChanges) {
        let draft = self.repos.entry(repo.root.clone()).or_default();
        draft.message.clone_from(&repo.message);
        draft.proposed.clone_from(&repo.message);
    }

    pub fn has_file(&self, root: &Path, file: &ChangedFile) -> bool {
        self.repos.get(root).map_or(file.before != Before::Yes, |repo| repo.has(file))
    }

    fn set_file(&mut self, root: &Path, path: &str, commit: bool) {
        self.repos.entry(root.to_owned()).or_default().files.insert(path.into(), commit);
    }

    /// The user decides on a file. The first one of a repository that was left
    /// out comes back alone.
    pub fn choose(&mut self, repo: &RepoChanges, path: &str, commit: bool) {
        if !self.has_repo(repo) {
            repo.files.iter().for_each(|file| self.set_file(&repo.root, &file.path, false));
            self.repos.entry(repo.root.clone()).or_default().skipped = false;
        }
        self.set_file(&repo.root, path, commit);
    }

    /// Whether something of a repository is committed.
    pub fn has_repo(&self, repo: &RepoChanges) -> bool {
        let skipped = self.repos.get(&repo.root).is_some_and(|draft| draft.skipped);
        let some = repo.more_files > 0 || repo.files.iter().any(|f| self.has_file(&repo.root, f));
        repo.commit.is_none() && !skipped && some
    }

    /// Whether all that is listed is committed.
    pub fn has_all(&self, repo: &RepoChanges) -> bool {
        self.has_repo(repo) && repo.files.iter().all(|f| self.has_file(&repo.root, f))
    }

    /// Leaves out a whole repository, or takes it back with the files that it
    /// had: with all of them, if it had none.
    pub fn set_repo(&mut self, repo: &RepoChanges, commit: bool) {
        self.repos.entry(repo.root.clone()).or_default().skipped = !commit;
        if commit && !self.has_repo(repo) {
            repo.files.iter().for_each(|file| self.set_file(&repo.root, &file.path, true));
        }
    }

    /// The repositories with something to commit.
    fn chosen<'a>(&'a self, flow: &'a Flow) -> impl Iterator<Item = &'a RepoChanges> {
        flow.repos.iter().filter(|repo| self.has_repo(repo))
    }

    pub fn commits(&self, flow: &Flow) -> Vec<RepoCommit> {
        let commit = |repo: &RepoChanges| RepoCommit {
            root: repo.root.clone(),
            message: self.message(&repo.root).trim().into(),
            leave_out: repo
                .files
                .iter()
                .filter(|file| !self.has_file(&repo.root, file))
                .map(|file| file.path.clone())
                .collect(),
        };
        self.chosen(flow).map(commit).collect()
    }

    /// The repository that can't be committed because it has no message.
    pub fn missing<'a>(&'a self, flow: &'a Flow) -> Option<&'a RepoChanges> {
        self.chosen(flow).find(|repo| self.message(&repo.root).trim().is_empty())
    }

    /// What happens with the approval.
    pub fn action(&self, flow: &Flow, commits: bool) -> String {
        let chosen: Vec<_> = self.chosen(flow).collect();
        match chosen.as_slice() {
            _ if !commits || flow.repos.is_empty() => "Approve".into(),
            [] if flow.repos.iter().all(|repo| repo.commit.is_some()) => "Finish".into(),
            [] => "Approve without a commit".into(),
            [repo] => format!("Commit in {}", repo.name),
            many => format!("Commit in {} repositories", many.len()),
        }
    }
}

/// What the guard found in the proposed message and is still in the one of
/// the user.
pub fn message_traces<'a>(repo: &'a RepoChanges, message: &'a str) -> impl Iterator<Item = &'a str> {
    traces(repo, |place| *place == TracePlace::Message).filter(|text| message.contains(text))
}

pub fn branch_traces(repo: &RepoChanges) -> impl Iterator<Item = &str> {
    traces(repo, |place| *place == TracePlace::Branch)
}

pub fn file_traces<'a>(repo: &'a RepoChanges, path: &'a str) -> impl Iterator<Item = &'a str> {
    traces(repo, move |place| matches!(place, TracePlace::File(file) if file == path))
}

/// The ones in files that are not listed.
pub fn other_traces(repo: &RepoChanges) -> impl Iterator<Item = &Trace> {
    let listed = |path: &String| repo.files.iter().any(|file| file.path == *path);
    repo.traces.iter().filter(move |t| matches!(&t.place, TracePlace::File(path) if !listed(path)))
}

fn traces<'a>(
    repo: &'a RepoChanges,
    here: impl Fn(&TracePlace) -> bool + 'a,
) -> impl Iterator<Item = &'a str> {
    repo.traces.iter().filter(move |trace| here(&trace.place)).map(|trace| trace.text.as_str())
}

#[cfg(test)]
mod tests {
    use bc_proto::{FileChange, LineCount};

    use super::*;

    fn flow(session: &str, stage: Stage) -> Flow {
        Flow {
            id: session.into(),
            session: Some(session.into()),
            agent: None,
            plan: None,
            project: 1,
            task: Some("Fix the login".into()),
            stage,
            revision: 7,
            since: 3,
            summary: None,
            review: None,
            round: 0,
            max_rounds: 2,
            checks: vec![],
            dismissed: vec![],
            reason: None,
            repos: vec![],
        }
    }

    fn file(path: &str, before: Before) -> ChangedFile {
        let lines = Some(LineCount { added: 2, removed: 1 });
        ChangedFile { path: path.into(), change: FileChange::Modified, lines, before }
    }

    fn repo(name: &str, files: Vec<ChangedFile>) -> RepoChanges {
        RepoChanges {
            root: format!("/work/{name}").into(),
            name: name.into(),
            branch: Some("main".into()),
            message: format!("fix({name}): login"),
            files,
            more_files: 0,
            made: vec![],
            traces: vec![],
            commit: None,
        }
    }

    fn approval() -> Flow {
        let api =
            repo("api", vec![file("old", Before::Yes), file("a", Before::No), file("b", Before::Partly)]);
        Flow { repos: vec![api, repo("web", vec![file("c", Before::No)])], ..flow("a", Stage::Approval) }
    }

    fn draft(flow: &Flow) -> Draft {
        let mut draft = Draft::default();
        draft.update(flow);
        draft
    }

    #[test]
    fn what_was_there_before_stays_out_by_default() {
        let flow = approval();
        let draft = draft(&flow);
        let commits = draft.commits(&flow);
        assert_eq!(commits[0].leave_out, ["old"]);
        assert_eq!((commits[0].message.as_str(), commits.len()), ("fix(api): login", 2));
        assert!(!draft.has_all(&flow.repos[0]) && draft.has_all(&flow.repos[1]));
        assert_eq!(draft.action(&flow, true), "Commit in 2 repositories");
        assert_eq!(draft.action(&flow, false), "Approve");
    }

    #[test]
    fn a_repository_without_files_is_not_committed() {
        let flow = approval();
        let (api, web) = (&flow.repos[0], &flow.repos[1]);
        let mut draft = draft(&flow);
        draft.set_file(&web.root, "c", false);
        assert!(!draft.has_repo(web));
        assert_eq!(draft.action(&flow, true), "Commit in api");
        draft.set_repo(api, false);
        assert!(draft.commits(&flow).is_empty());
        assert_eq!(draft.action(&flow, true), "Approve without a commit");
        // It comes back as it was; one without any file, with all of them.
        draft.set_repo(api, true);
        draft.set_repo(web, true);
        let left: Vec<_> = draft.commits(&flow).into_iter().map(|commit| commit.leave_out).collect();
        assert_eq!(left, [vec!["old".to_owned()], vec![]]);
    }

    #[test]
    fn a_file_brings_its_repository_back_without_the_others() {
        let flow = approval();
        let api = &flow.repos[0];
        let mut draft = draft(&flow);
        draft.set_repo(api, false);
        draft.choose(api, "b", true);
        assert_eq!(draft.commits(&flow)[0].leave_out, ["old", "a"]);
        draft.choose(api, "old", true);
        assert_eq!(draft.commits(&flow)[0].leave_out, ["a"]);
    }

    #[test]
    fn files_that_are_not_listed_are_committed_too() {
        let mut flow = approval();
        flow.repos[1].more_files = 3;
        let mut draft = draft(&flow);
        draft.set_file(&flow.repos[1].root, "c", false);
        assert_eq!(draft.commits(&flow)[1].leave_out, ["c"]);
    }

    #[test]
    fn what_was_committed_is_done() {
        let mut flow = approval();
        flow.repos[0].commit = Some("1a2b3c4".into());
        let draft = draft(&flow);
        assert_eq!(draft.commits(&flow).len(), 1);
        flow.repos[1].commit = Some("5d6e7f8".into());
        assert_eq!(draft.action(&flow, true), "Finish");
    }

    #[test]
    fn a_message_is_needed_only_where_there_is_a_commit() {
        let flow = approval();
        let mut draft = draft(&flow);
        assert!(draft.missing(&flow).is_none());
        draft.set_message(&flow.repos[1].root, " \n".into());
        assert_eq!(draft.missing(&flow).map(|repo| repo.name.as_str()), Some("web"));
        draft.set_repo(&flow.repos[1], false);
        assert!(draft.missing(&flow).is_none());
    }

    #[test]
    fn a_new_revision_does_not_lose_what_was_written() {
        let mut flow = approval();
        let mut draft = draft(&flow);
        let (api, web) = (flow.repos[0].root.clone(), flow.repos[1].root.clone());
        draft.set_message(&api, "mine".into());
        draft.set_file(&api, "a", false);
        draft.feedback = "Not yet".into();
        flow.revision += 2;
        flow.repos[1].message = "another one".into();
        draft.update(&flow);
        assert_eq!((draft.message(&api), draft.message(&web)), ("mine", "another one"));
        assert_eq!(draft.feedback, "Not yet");
        assert_eq!(draft.commits(&flow)[0].leave_out, ["old", "a"]);
        assert!(!draft.has_newer(&flow.repos[0]), "the proposal is the same");

        flow.repos[0].message = "a better one".into();
        draft.update(&flow);
        assert_eq!(draft.message(&api), "mine");
        assert!(draft.has_newer(&flow.repos[0]));
        draft.use_proposed(&flow.repos[0]);
        assert_eq!(draft.message(&api), "a better one");
        assert!(!draft.has_newer(&flow.repos[0]));
    }

    #[test]
    fn another_task_starts_from_nothing() {
        let mut flow = approval();
        let root = flow.repos[0].root.clone();
        let mut draft = draft(&flow);
        draft.set_message(&root, "mine".into());
        flow.task = Some("Another".into());
        draft.update(&flow);
        assert_eq!(draft.message(&root), "fix(api): login");
        draft.set_message(&root, "mine".into());
        flow.revision = 1;
        draft.update(&flow);
        assert_eq!(draft.message(&root), "fix(api): login");
    }

    #[test]
    fn traces_are_shown_where_they_are() {
        let trace = |place, text: &str| Trace { place, text: text.into() };
        let mut api = approval().repos.remove(0);
        api.traces = vec![
            trace(TracePlace::Message, "Claude"),
            trace(TracePlace::Branch, "bcode/"),
            trace(TracePlace::File("a".into()), "AI wrote this"),
            trace(TracePlace::File("hidden".into()), "x"),
        ];
        assert_eq!(message_traces(&api, "by Claude").collect::<Vec<_>>(), ["Claude"]);
        assert_eq!(message_traces(&api, "by me").count(), 0, "the user removed it");
        assert_eq!(branch_traces(&api).collect::<Vec<_>>(), ["bcode/"]);
        assert_eq!(file_traces(&api, "a").collect::<Vec<_>>(), ["AI wrote this"]);
        assert_eq!(file_traces(&api, "b").count(), 0);
        assert_eq!(other_traces(&api).count(), 1);
    }
}
