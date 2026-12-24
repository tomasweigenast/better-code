//! Branches and worktrees of our own, and what is merged between them. The
//! user's branches only move in [`Git::advance`] and [`Git::take_back`].

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bc_proto::CommitInfo;
use serde::{Deserialize, Serialize};

use super::{COMMIT_TIMEOUT, Git, TIMEOUT, checked, checked_in, run, settled};

/// The id that git gives to what does not exist.
const NOTHING: &str = "0000000000000000000000000000000000000000";
/// Files that are read to look for the marks of a conflict.
const MARKED_MAX: u64 = 32 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merged {
    /// There is a new commit.
    Done,
    /// It was there already.
    Nothing,
    /// In these files. The merge waits for somebody to solve them.
    Conflicts(Vec<Conflict>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub path: String,
    /// Whether git wrote both sides in the file. If not, only who solves it
    /// can say when it is solved: with `git add` or `git rm`.
    pub marks: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// None if no branch is checked out.
    pub branch: Option<String>,
}

/// The whole name of a branch, which git does not take for anything else.
fn full(branch: &str) -> String {
    format!("refs/heads/{branch}")
}

/// With more files in the way of a branch, only some are named.
const MOST_IN_THE_WAY: usize = 5;

impl Git {
    /// The commit that a name stands for, if there is one.
    pub fn commit_id(&self, root: &Path, name: &str) -> Result<Option<String>> {
        ensure!(!name.starts_with('-'), "{name} is not the name of a commit");
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")]);
        let output = run(command, b"", TIMEOUT)?;
        Ok(output.ok.then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    pub fn tip(&self, root: &Path, branch: &str) -> Result<Option<String>> {
        self.commit_id(root, &full(branch))
    }

    /// The branches here and the ones known of other places, without `origin/`.
    pub fn branches(&self, root: &Path) -> Result<Vec<String>> {
        let list = self.text(root, &["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"])?;
        let names = list.lines().filter_map(|name| {
            let remote = || name.strip_prefix("refs/remotes/")?.split_once('/').map(|(_, name)| name);
            name.strip_prefix("refs/heads/").or_else(remote)
        });
        Ok(names.map(str::to_owned).collect())
    }

    pub fn worktrees(&self, root: &Path) -> Result<Vec<Worktree>> {
        let list = self.text(root, &["worktree", "list", "--porcelain", "-z"])?;
        let mut worktrees: Vec<Worktree> = vec![];
        for line in list.split('\0') {
            if let Some(path) = line.strip_prefix("worktree ") {
                worktrees.push(Worktree { path: path.into(), branch: None });
            } else if let (Some(branch), Some(last)) =
                (line.strip_prefix("branch refs/heads/"), worktrees.last_mut())
            {
                last.branch = Some(branch.to_owned());
            }
        }
        Ok(worktrees)
    }

    /// Makes a worktree with a new branch at a commit. What an earlier try
    /// left half made is made again: call it only if nobody worked there.
    pub fn add_worktree(&self, root: &Path, path: &Path, branch: &str, at: &str) -> Result<()> {
        settled(|| self.make_worktree(root, path, branch, at))
    }

    fn make_worktree(&self, root: &Path, path: &Path, branch: &str, at: &str) -> Result<()> {
        self.discard_worktree(root, path)?;
        if let Some(tip) = self.tip(root, branch)? {
            ensure!(tip == at, "there is already a branch {branch}");
            self.delete_branch(root, branch)?;
        }
        std::fs::create_dir_all(path.parent().unwrap_or(path))?;
        let mut command = self.command(root);
        command.args(["worktree", "add", "-q", "--no-track", "-b", branch]).arg(path).arg(at);
        // Files may go through filters, and hooks of the user run.
        checked(command, b"", COMMIT_TIMEOUT).map(drop)
    }

    /// The same without a branch.
    pub fn add_detached(&self, root: &Path, path: &Path, at: &str) -> Result<()> {
        settled(|| {
            self.discard_worktree(root, path)?;
            std::fs::create_dir_all(path.parent().unwrap_or(path))?;
            let mut command = self.command(root);
            command.args(["worktree", "add", "-q", "--detach"]).arg(path).arg(at);
            checked(command, b"", COMMIT_TIMEOUT).map(drop)
        })
    }

    /// Removes a worktree with all that is in it. Does nothing if it is not there.
    pub fn discard_worktree(&self, root: &Path, path: &Path) -> Result<()> {
        let known = self.worktrees(root)?.into_iter().any(|worktree| same(&worktree.path, path));
        if known && path.exists() {
            let mut command = self.command(root);
            // Twice, also if it is locked.
            command.args(["worktree", "remove", "--force", "--force"]).arg(path);
            // It fails with one that is damaged, which goes anyway.
            let _ = checked(command, b"", TIMEOUT);
        }
        if path.exists() {
            std::fs::remove_dir_all(path).with_context(|| format!("removing {}", path.display()))?;
        }
        self.text(root, &["worktree", "prune"]).map(drop)
    }

    /// The worktree of a branch that has none any more.
    pub fn restore_worktree(&self, root: &Path, path: &Path, branch: &str) -> Result<()> {
        settled(|| {
            self.discard_worktree(root, path)?;
            std::fs::create_dir_all(path.parent().unwrap_or(path))?;
            let mut command = self.command(root);
            command.args(["worktree", "add", "-q"]).arg(path).arg(branch);
            checked(command, b"", COMMIT_TIMEOUT).map(drop)
        })
    }

    /// Moves to a commit that has all of the one that is checked out.
    pub fn forward(&self, worktree: &Path, commit: &str) -> Result<()> {
        self.text(worktree, &["merge", "-q", "--ff-only", "--no-autostash", commit]).map(drop)
    }

    /// Whether somebody left there something that is not in a commit.
    pub fn is_dirty(&self, worktree: &Path) -> Result<bool> {
        Ok(!self.text(worktree, &["status", "--porcelain", "--untracked-files=all"])?.is_empty())
    }

    /// With its settings and its log.
    pub fn delete_branch(&self, root: &Path, branch: &str) -> Result<()> {
        self.text(root, &["branch", "-q", "-D", "--", branch]).map(drop)
    }

    /// Whether some branch, here or in another place, has a commit. Without
    /// the ones that `ignored` says.
    pub fn is_elsewhere(&self, root: &Path, commit: &str, ignored: &[String]) -> Result<bool> {
        let list = self.text(
            root,
            &[
                "for-each-ref",
                "--contains",
                commit,
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ],
        )?;
        Ok(list.lines().any(|name| !ignored.iter().any(|branch| full(branch) == name)))
    }

    pub fn is_ancestor(&self, root: &Path, old: &str, new: &str) -> Result<bool> {
        let mut command = self.command(root);
        command.args(["merge-base", "--is-ancestor", old, new]);
        Ok(run(command, b"", TIMEOUT)?.ok)
    }

    pub fn merge_base(&self, root: &Path, one: &str, other: &str) -> Result<Option<String>> {
        let mut command = self.command(root);
        command.args(["merge-base", one, other]);
        let output = run(command, b"", TIMEOUT)?;
        Ok(output.ok.then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    /// The commits of `to` that `from` does not have, oldest first.
    pub fn commits(&self, root: &Path, from: Option<&str>, to: &str) -> Result<Vec<CommitInfo>> {
        let each = |entry: &str| {
            let (id, message) = entry.trim_start_matches('\n').split_once('\n')?;
            Some(CommitInfo { id: id.to_owned(), title: message.to_owned() })
        };
        let log = self.log(root, from, to, "%H%n%s")?;
        Ok(log.iter().filter_map(|entry| each(entry)).collect())
    }

    /// Their whole messages.
    pub fn messages(&self, root: &Path, from: Option<&str>, to: &str) -> Result<Vec<String>> {
        self.log(root, from, to, "%B")
    }

    fn log(&self, root: &Path, from: Option<&str>, to: &str, format: &str) -> Result<Vec<String>> {
        let range = from.map_or_else(|| to.to_owned(), |from| format!("{from}..{to}"));
        let format = format!("--format={format}");
        let log = self.text(root, &["log", "--topo-order", "--reverse", "-z", &format, &range, "--"])?;
        Ok(log.split('\0').map(str::to_owned).filter(|entry| !entry.trim().is_empty()).collect())
    }

    /// Merges a commit into what is checked out, always with this message:
    /// the one of git says the name of the branch.
    pub fn merge(&self, worktree: &Path, commit: &str, message: &str) -> Result<Merged> {
        let before = self.head(worktree)?;
        let mut command = self.command(worktree);
        command.args(["merge", "-q", "--no-ff", "--no-log", "--no-edit", "--no-autostash", "--no-squash"]);
        command.args(["-m", message, commit]);
        let merged = checked(command, b"", COMMIT_TIMEOUT);
        let conflicts = self.conflicts(worktree)?;
        if !conflicts.is_empty() {
            let marked = |path: String| Conflict { marks: has_marks(&worktree.join(&path)), path };
            return Ok(Merged::Conflicts(conflicts.into_iter().map(marked).collect()));
        }
        merged?;
        Ok(if self.head(worktree)? == before { Merged::Nothing } else { Merged::Done })
    }

    pub fn conflicts(&self, worktree: &Path) -> Result<Vec<String>> {
        let list = self.text(worktree, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
        Ok(list.split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect())
    }

    /// The commit that is being merged, if a merge did not end.
    pub fn merging(&self, worktree: &Path) -> Result<Option<String>> {
        self.commit_id(worktree, "MERGE_HEAD")
    }

    /// Forgets everything that is not in a commit: only where nobody works.
    pub fn reset(&self, worktree: &Path) -> Result<()> {
        // Also ends a merge.
        self.text(worktree, &["reset", "-q", "--hard"])?;
        self.text(worktree, &["clean", "-q", "-fd"]).map(drop)
    }

    /// The conflicts that nobody solved yet.
    pub fn unsolved(&self, worktree: &Path, conflicts: &[Conflict]) -> Result<Vec<String>> {
        let listed = self.conflicts(worktree)?;
        let unsolved = conflicts.iter().filter(|conflict| {
            let path = worktree.join(&conflict.path);
            // Removing the file solves it.
            path.exists() && if conflict.marks { has_marks(&path) } else { listed.contains(&conflict.path) }
        });
        Ok(unsolved.map(|conflict| conflict.path.clone()).collect())
    }

    /// Commits a merge whose conflicts were solved.
    pub fn finish_merge(&self, worktree: &Path, message: &str) -> Result<String> {
        ensure!(self.merging(worktree)?.is_some(), "there is no merge to finish: somebody ended it");
        checked_in(self.command(worktree), &["add", "-A"], b"")?;
        let mut command = self.command(worktree);
        command.args(["commit", "-q", "--no-edit", "--cleanup=whitespace", "-m", message]);
        checked(command, b"", COMMIT_TIMEOUT)?;
        self.head(worktree)?.context("git did not say which commit it made")
    }

    /// Why a branch cannot move to a commit that comes after it without
    /// touching what the user has at hand, if so.
    pub fn in_the_way(&self, root: &Path, branch: &str, to: &str) -> Result<Option<String>> {
        let Some(checkout) = self.checkout(root, branch)? else { return Ok(None) };
        for (name, what) in [("MERGE_HEAD", "a merge"), ("CHERRY_PICK_HEAD", "a cherry-pick")] {
            if self.commit_id(&checkout, name)?.is_some() {
                return Ok(Some(format!("{what} is not finished in {}", checkout.display())));
            }
        }
        // The same that the merge will do, on another index and without files.
        let index = checkout.join(self.text(&checkout, &["rev-parse", "--git-path", "index"])?);
        let dir = tempfile::Builder::new().prefix("bc-git-").tempdir()?;
        let copy = dir.path().join("index");
        if index.is_file() {
            std::fs::copy(&index, &copy).context("reading the index")?;
        }
        let command = || {
            let mut command = self.command(&checkout);
            command.env("GIT_INDEX_FILE", &copy);
            command
        };
        let mut refresh = command();
        refresh.args(["update-index", "-q", "--refresh"]);
        // It fails if there are changes, which is not what is asked here.
        run(refresh, b"", TIMEOUT)?;
        let mut trial = command();
        trial.args(["read-tree", "-n", "-m", "-u", "HEAD", to]);
        let output = run(trial, b"", TIMEOUT)?;
        if output.ok {
            return Ok(None);
        }
        let files = self.changed_in_both(&checkout, to)?;
        Ok(Some(match files.is_empty() {
            // Such as a file where a folder has to be.
            true => output.stderr.trim().trim_start_matches("error: ").to_owned(),
            false => {
                let more = files.len().saturating_sub(MOST_IN_THE_WAY);
                let some = files[..files.len() - more].join(", ");
                if more > 0 { format!("{some} and {more} more") } else { some }
            }
        }))
    }

    /// The files that differ in a commit and that have changes, or are not in
    /// git at all.
    fn changed_in_both(&self, checkout: &Path, to: &str) -> Result<Vec<String>> {
        let files = |args: &[&str]| -> Result<Vec<String>> {
            let text = self.text(checkout, args)?;
            Ok(text.split('\0').filter(|file| !file.is_empty()).map(str::to_owned).collect())
        };
        let diff = ["diff", "--no-renames", "--name-only", "-z"];
        let mine = files(&[&diff[..], &["HEAD"]].concat())?;
        let added = files(&[&diff[..], &["--diff-filter=A", "HEAD", to]].concat())?;
        let mut theirs = files(&[&diff[..], &["HEAD", to]].concat())?;
        let in_the_way = |file: &String| {
            mine.contains(file) || added.contains(file) && checkout.join(file).symlink_metadata().is_ok()
        };
        theirs.retain(in_the_way);
        Ok(theirs)
    }

    /// The worktree where a branch is checked out.
    pub fn checkout(&self, root: &Path, branch: &str) -> Result<Option<PathBuf>> {
        let worktrees = self.worktrees(root)?.into_iter();
        let mut of_it = worktrees.filter(|worktree| worktree.branch.as_deref() == Some(branch));
        Ok(of_it.next().map(|worktree| worktree.path))
    }

    /// Moves a branch forward, with the files of whoever has it checked out.
    /// `from` is where it has to be, or None if it must not exist. Nothing
    /// happens if it is there already.
    pub fn advance(&self, root: &Path, branch: &str, from: Option<&str>, to: &str) -> Result<()> {
        let now = self.tip(root, branch)?;
        if now.as_deref() == Some(to) {
            return Ok(());
        }
        ensure!(now.as_deref() == from, "the branch {branch} moved meanwhile");
        match self.checkout(root, branch)? {
            Some(checkout) => {
                let merged = self.text(&checkout, &["merge", "-q", "--ff-only", "--no-autostash", to]);
                let Err(e) = merged else { return Ok(()) };
                if self.tip(root, branch)?.as_deref() == from {
                    // Git changes the files first, and a hook may refuse the
                    // rest. This only undoes that, if it got to it.
                    let undone = self.text(&checkout, &["read-tree", "-m", "-u", to, "HEAD"]);
                    undone.with_context(|| {
                        format!("{e:#}; and its changes stayed in {}", checkout.display())
                    })?;
                }
                Err(e)
            }
            None => {
                let name = full(branch);
                self.text(root, &["update-ref", &name, to, from.unwrap_or(NOTHING)]).map(drop)
            }
        }
    }

    /// Undoes [`Self::advance`], unless something happened after it.
    pub fn take_back(&self, root: &Path, branch: &str, from: Option<&str>, to: &str) -> Result<()> {
        if self.tip(root, branch)?.as_deref() != Some(to) {
            return Ok(());
        }
        match (self.checkout(root, branch)?, from) {
            // Keeps what is not committed.
            (Some(checkout), Some(from)) => self.text(&checkout, &["reset", "-q", "--keep", from]).map(drop),
            (Some(_), None) => bail!("the branch {branch} is checked out"),
            (None, Some(from)) => self.text(root, &["update-ref", &full(branch), from, to]).map(drop),
            (None, None) => self.delete_branch(root, branch),
        }
    }
}

/// Whether two branches cannot exist at the same time: git keeps `a/b` in a
/// directory `a`, and some file systems don't tell `A` from `a`.
pub fn collide(one: &str, other: &str) -> bool {
    let (one, other) = (one.to_lowercase(), other.to_lowercase());
    let inside = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'));
    one == other || inside(&one, &other) || inside(&other, &one)
}

fn same(one: &Path, other: &Path) -> bool {
    one == other || one.canonicalize().is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

fn has_marks(file: &Path) -> bool {
    let is_text = file.metadata().is_ok_and(|data| data.is_file() && data.len() <= MARKED_MAX);
    let Some(text) = is_text.then(|| std::fs::read(file).ok()).flatten() else { return false };
    let starts = |mark: &[u8]| text.split(|b| *b == b'\n').any(|line| line.starts_with(mark));
    !text.contains(&0) && (starts(b"<<<<<<< ") || starts(b">>>>>>> "))
}

#[cfg(all(test, unix))]
#[path = "worktree_tests.rs"]
mod tests;
