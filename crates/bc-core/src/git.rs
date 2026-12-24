//! What changed in a repository, and commits. Only the last step of a commit
//! changes anything: to look at the changes, an index and an object store of
//! our own are used, outside the repository.

mod remote;
mod worktree;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::diff::is_generated;
use bc_domain::guard;
use bc_proto::{Before, ChangedFile, FileChange, LineCount, Project, RepoCommit, Trace};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::projects::repo_root;

pub use remote::PullRequest;
pub use worktree::{Conflict, Merged, collide};

/// Files that are listed. The user is told how many more there are.
const FILES_MAX: usize = 1000;
/// Of a patch, for a client and for the guard.
const PATCH_MAX: usize = 2 << 20;
const GUARD_MAX: usize = 64 << 20;
const TOO_BIG: &str = "the changes are too big to look for traces of better-code in them";
const MADE_MAX: usize = 20;

const TIMEOUT: Duration = Duration::from_secs(120);
/// How long a worktree can take to be made, before its files are written.
const HALF_MADE: Duration = Duration::from_secs(2);
/// The user's hooks may run all their tests.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// The tree of a repository without commits.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Whatever the user chose for theirs.
const PATCH: [&str; 8] = [
    "diff-index",
    "--cached",
    "--no-renames",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "-p",
];

/// How git is run: with the environment of the user, and nothing of ours.
#[derive(Clone, Default)]
pub struct Git {
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub root: PathBuf,
    pub name: String,
    /// What its changes are compared with. None for the last commit.
    pub since: Option<String>,
}

/// What a repository was when a task started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Base {
    pub head: Option<String>,
    /// The content of the files with uncommitted changes, empty if deleted.
    pub changed: BTreeMap<String, String>,
}

/// The repositories of a project, each one once, in the order of the folders.
pub fn repos(project: &Project) -> Vec<Repo> {
    let mut repos: Vec<Repo> = vec![];
    for folder in &project.folders {
        // Now, not when the folder was added: `git init` may have come later.
        let Some(root) = repo_root(&folder.path) else { continue };
        if repos.iter().any(|repo| repo.root == root) {
            continue;
        }
        let own = root.file_name().map(|name| name.to_string_lossy().into_owned());
        let base = if root == folder.path { folder.alias.clone() } else { own.unwrap_or_default() };
        let mut name = base.clone();
        let mut n = 2;
        while repos.iter().any(|repo| repo.name == name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        repos.push(Repo { root, name, since: None });
    }
    repos
}

struct Output {
    ok: bool,
    stdout: Vec<u8>,
    stderr: String,
}

impl Git {
    fn command(&self, root: &Path) -> Command {
        let mut command = Command::new("git");
        if !self.env.is_empty() {
            command.env_clear().envs(self.env.iter().map(|(name, value)| (name, value)));
        }
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_PREFIX"] {
            command.env_remove(name);
        }
        command.env("GIT_TERMINAL_PROMPT", "0").current_dir(root);
        // File names are what they are, not patterns.
        command.args([
            "--literal-pathspecs",
            "-c",
            "core.quotePath=false",
            "-c",
            "advice.addEmbeddedRepo=false",
        ]);
        command
    }

    fn text(&self, root: &Path, args: &[&str]) -> Result<String> {
        settled(|| {
            let mut command = self.command(root);
            command.arg("--no-optional-locks").args(args);
            Ok(String::from_utf8_lossy(&checked(command, b"", TIMEOUT)?).trim_end().to_owned())
        })
    }

    /// The commit that is checked out. None before the first one.
    pub fn head(&self, root: &Path) -> Result<Option<String>> {
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
        let output = run(command, b"", TIMEOUT)?;
        // It also says nothing when this is not a repository.
        ensure!(output.ok || output.stderr.trim().is_empty(), "git: {}", output.stderr.trim());
        Ok(output.ok.then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    pub fn branch(&self, root: &Path) -> Result<Option<String>> {
        let mut command = self.command(root);
        command.args(["symbolic-ref", "-q", "--short", "HEAD"]);
        let output = run(command, b"", TIMEOUT)?;
        Ok(output.ok.then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned()))
    }

    /// The messages of the commits since `base`, newest first.
    pub fn made(&self, root: &Path, base: Option<&str>) -> Result<Vec<String>> {
        let Some(head) = self.head(root)? else { return Ok(vec![]) };
        if base == Some(&head) {
            return Ok(vec![]);
        }
        let range = base.map_or_else(|| head.clone(), |base| format!("{base}..{head}"));
        let max = format!("-{MADE_MAX}");
        let messages = self.text(root, &["log", &max, "-z", "--format=%B", &range, "--"])?;
        Ok(messages.split('\0').map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()).collect())
    }

    /// The patch between two commits: all, or of a file.
    pub fn patch(&self, root: &Path, from: &str, to: &str, path: Option<&str>) -> Result<String> {
        let mut args = vec!["diff-tree", "-r"];
        args.extend(&PATCH[2..]);
        args.extend([from, to, "--"]);
        args.extend(path);
        Ok(cut(self.text(root, &args)?))
    }

    fn between(&self, root: &Path, from: &str, to: &str) -> Result<Vec<Change>> {
        let diff = ["diff-tree", "-r", "--no-renames", "-z"];
        let output =
            |what: &[&str]| checked_in(self.command(root), &[&diff[..], what, &[from, to]].concat(), b"");
        read_files(&output(&["--raw", "--no-abbrev"])?, &output(&["--numstat"])?)
    }

    /// The files that changed between two commits, and how many more.
    pub fn files(&self, root: &Path, from: &str, to: &str) -> Result<(Vec<ChangedFile>, usize)> {
        Ok(listed(&self.between(root, from, to)?, &Base::default()))
    }

    /// What the guard finds in what was added between two commits.
    pub fn traces(&self, root: &Path, from: &str, to: &str) -> Result<Vec<Trace>> {
        let args = [&["diff-tree", "-r"], &PATCH[2..], &["-U0", from, to]].concat();
        let patch = checked_in(self.command(root), &args, b"")?;
        ensure!(patch.len() <= GUARD_MAX, TOO_BIG);
        Ok(traces(self.between(root, from, to)?.iter(), &patch))
    }

    /// The first line of the message of a commit.
    pub fn title(&self, root: &Path, commit: &str) -> Result<String> {
        self.text(root, &["log", "-1", "--format=%s", commit, "--"])
    }

    /// The first lines of the last commits, newest first.
    pub fn titles(&self, root: &Path, count: usize) -> Result<Vec<String>> {
        let Some(head) = self.head(root)? else { return Ok(vec![]) };
        let titles = self.text(root, &["log", &format!("-{count}"), "--format=%s", &head, "--"])?;
        Ok(titles.lines().map(str::to_owned).collect())
    }

    pub fn base(&self, root: &Path) -> Result<Base> {
        let changes = self.changes(root)?;
        let changed = changes.files.iter().map(|file| (file.name(), file.content.clone())).collect();
        Ok(Base { head: changes.head.clone(), changed })
    }

    /// Everything that is not committed, without what git ignores.
    pub fn changes(&self, root: &Path) -> Result<Changes> {
        self.changes_since(root, None)
    }

    /// Also what was committed after `since`, for who only looks at it.
    pub fn changes_since(&self, root: &Path, since: Option<&str>) -> Result<Changes> {
        let head = self.head(root)?;
        let since = since.or(head.as_deref()).unwrap_or(EMPTY_TREE).to_owned();
        let place = |name: &str| self.text(root, &["rev-parse", "--git-path", name]).map(|p| root.join(p));
        let (index, objects) = (place("index")?, place("objects")?);
        let mut changes = Changes {
            git: self.clone(),
            root: root.to_owned(),
            head,
            since,
            tree: String::new(),
            files: vec![],
            objects,
            dir: tempfile::Builder::new().prefix("bc-git-").tempdir()?,
        };
        std::fs::create_dir(changes.dir.path().join("objects"))?;
        if index.is_file() {
            // It knows which files did not change.
            std::fs::copy(&index, changes.dir.path().join("index")).context("reading the index")?;
        }
        changes.text(&["add", "-u"])?;
        let new = changes.output(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        // A repository inside this one ends in a slash: it is not part of it.
        let new = list(new.split(|b| *b == 0).filter(|path| !path.is_empty() && !path.ends_with(b"/")));
        if !new.is_empty() {
            let add = ["add", "--pathspec-from-file=-", "--pathspec-file-nul"];
            checked_in(changes.command(), &add, &new)?;
        }
        changes.tree = changes.text(&["write-tree"])?;
        changes.read_files()?;
        Ok(changes)
    }

    /// Commits the changes that are not left out, and returns the new commit.
    /// What else is in the user's index stays there. The hooks of the user run.
    pub fn commit(&self, changes: &Changes, commit: &RepoCommit) -> Result<String> {
        let root = &changes.root;
        let files: Vec<_> = changes.chosen(&commit.leave_out).collect();
        ensure!(!files.is_empty(), "there is nothing to commit");
        // Git only commits by name what it knows.
        let new = files.iter().filter(|file| file.change == FileChange::Added);
        let known = checked_in(self.command(root), &["ls-files", "-z"], b"")?;
        let known: BTreeSet<&[u8]> = known.split(|b| *b == 0).collect();
        let unknown = list(new.map(|file| file.path.as_slice()).filter(|path| !known.contains(path)));
        let paths = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        if !unknown.is_empty() {
            checked_in(self.command(root), &[&["add", "-N"], &paths[..]].concat(), &unknown)?;
        }
        let mut message = tempfile::NamedTempFile::new()?;
        writeln!(message, "{}", commit.message.trim())?;
        let mut command = self.command(root);
        command
            .args(["commit", "-q", "--only", "--cleanup=whitespace"])
            .args(paths)
            .arg("-F")
            .arg(message.path());
        let committed =
            checked(command, &list(files.iter().map(|file| file.path.as_slice())), COMMIT_TIMEOUT);
        if let Err(error) = committed {
            if !unknown.is_empty() {
                let forget = ["update-index", "--force-remove", "-z", "--stdin"];
                let _ = checked_in(self.command(root), &forget, &unknown);
            }
            return Err(error);
        }
        self.head(root)?.context("git did not say which commit it made")
    }

    /// Whether the last commit is one that was being made when the core
    /// stopped: the first one after `before`, with this message.
    pub fn was_committed(&self, root: &Path, before: Option<&str>, message: &str) -> Result<Option<String>> {
        let Some(head) = self.head(root)? else { return Ok(None) };
        if before == Some(&head) {
            return Ok(None);
        }
        let parent = self.text(root, &["log", "-1", "--format=%P", &head, "--"])?;
        let made = self.text(root, &["log", "-1", "--format=%s", &head, "--"])?;
        let same = message.trim().lines().next().is_some_and(|first| made.trim() == first.trim());
        Ok((parent == before.unwrap_or_default() && same).then_some(head))
    }

    /// Waits for a git of an earlier core that is still at work.
    pub fn wait_unlocked(&self, root: &Path, limit: Duration) -> Result<()> {
        let lock = root.join(self.text(root, &["rev-parse", "--git-path", "index.lock"])?);
        let end = Instant::now() + limit;
        while lock.exists() {
            ensure!(Instant::now() < end, "another git is using the repository: {} exists", lock.display());
            thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }
}

pub struct Changes {
    git: Git,
    root: PathBuf,
    pub head: Option<String>,
    /// What they are compared with.
    since: String,
    /// Of all the files as they are now.
    tree: String,
    files: Vec<Change>,
    objects: PathBuf,
    /// Our index and objects.
    dir: TempDir,
}

struct Change {
    path: Vec<u8>,
    change: FileChange,
    /// Its id and mode. Empty if it was deleted.
    content: String,
    lines: Option<LineCount>,
}

impl Change {
    fn name(&self) -> String {
        String::from_utf8_lossy(&self.path).into_owned()
    }
}

impl Changes {
    fn command(&self) -> Command {
        let mut command = self.git.command(&self.root);
        command.env("GIT_INDEX_FILE", self.dir.path().join("index"));
        command.env("GIT_OBJECT_DIRECTORY", self.dir.path().join("objects"));
        command.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.objects);
        command
    }

    fn output(&self, args: &[&str]) -> Result<Vec<u8>> {
        checked_in(self.command(), args, b"")
    }

    fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.output(args)?).trim_end().to_owned())
    }

    fn read_files(&mut self) -> Result<()> {
        let diff = ["diff-index", "--cached", "--no-renames", "-z"];
        let raw = self.output(&[&diff[..], &["--raw", "--no-abbrev", &self.since]].concat())?;
        let counts = self.output(&[&diff[..], &["--numstat", &self.since]].concat())?;
        self.files = read_files(&raw, &counts)?;
        Ok(())
    }

    /// Changes if any file does, or if there is a commit.
    pub fn fingerprint(&self) -> String {
        format!("{}:{}", self.since, self.tree)
    }

    /// For the user, and how many more there are.
    pub fn files(&self, base: &Base) -> (Vec<ChangedFile>, usize) {
        listed(&self.files, base)
    }

    /// The files that somebody has to read to know what a task did.
    pub fn to_read(&self, base: &Base) -> Vec<String> {
        let files = self.files.iter().filter(|file| {
            // Without lines there is nothing to read: an image, or another mode.
            file.lines.is_some_and(|lines| lines.added + lines.removed > 0)
        });
        let files = files.map(|file| (file.name(), &file.content));
        let files = files.filter(|(path, content)| base.changed.get(path) != Some(*content));
        files.map(|(path, _)| path).filter(|path| !is_generated(path)).collect()
    }

    pub fn has(&self, path: &str) -> bool {
        self.files.iter().any(|file| file.path == path.as_bytes() || file.name() == path)
    }

    fn chosen(&self, leave_out: &[String]) -> impl Iterator<Item = &Change> {
        let leave_out: BTreeSet<_> = leave_out.iter().map(String::as_str).collect();
        self.files.iter().filter(move |file| !leave_out.contains(file.name().as_str()))
    }

    /// A path that is not one of the changes, if there is one.
    pub fn unknown<'a>(&self, paths: &'a [String]) -> Option<&'a String> {
        let known: BTreeSet<_> = self.files.iter().map(Change::name).collect();
        paths.iter().find(|path| !known.contains(*path))
    }

    pub fn has_any(&self, leave_out: &[String]) -> bool {
        self.chosen(leave_out).next().is_some()
    }

    /// Of all the files, or of one.
    pub fn patch(&self, path: Option<&str>) -> Result<String> {
        let mut args = PATCH.to_vec();
        args.extend([&self.since, "--"]);
        args.extend(path);
        Ok(cut(self.text(&args)?))
    }

    /// Of the files that are not left out.
    pub fn patch_without(&self, leave_out: &[String]) -> Result<String> {
        if leave_out.is_empty() {
            return self.patch(None);
        }
        let chosen: Vec<String> = self.chosen(leave_out).map(Change::name).collect();
        let mut patch = String::new();
        // Not all at once: a command line has a limit.
        for paths in chosen.chunks(200) {
            let mut args = PATCH.to_vec();
            args.extend([&self.since, "--"]);
            args.extend(paths.iter().map(String::as_str));
            patch.push_str(&self.text(&args)?);
            patch.push('\n');
            if patch.len() > PATCH_MAX {
                break;
            }
        }
        Ok(cut(patch))
    }

    /// What the guard finds in the files that are not left out.
    pub fn traces(&self, leave_out: &[String]) -> Result<Vec<Trace>> {
        let patch = self.output(&[&PATCH[..], &["-U0", &self.since]].concat())?;
        ensure!(patch.len() <= GUARD_MAX, TOO_BIG);
        Ok(traces(self.chosen(leave_out), &patch))
    }
}

/// What git says with `--raw` and `--numstat`, both with `-z`.
fn read_files(raw: &[u8], counts: &[u8]) -> Result<Vec<Change>> {
    let mut lines = BTreeMap::new();
    for entry in counts.split(|b| *b == 0) {
        let mut fields = entry.splitn(3, |b| *b == b'\t');
        let mut number = || std::str::from_utf8(fields.next()?).ok()?.parse().ok();
        let count = number().zip(number()).map(|(added, removed)| LineCount { added, removed });
        if let Some(path) = fields.next() {
            lines.insert(path.to_vec(), count);
        }
    }
    // ":100644 100644 <id> <id> M", and then the path.
    let mut files = vec![];
    let mut entries = raw.split(|b| *b == 0);
    while let (Some(what), Some(path)) = (entries.next(), entries.next()) {
        let what = String::from_utf8_lossy(what);
        let fields: Vec<_> = what.trim_start_matches(':').split(' ').collect();
        let [_, mode, _, id, status] = fields[..] else { bail!("git said something odd: {what}") };
        let (change, content) = match status {
            "A" => (FileChange::Added, format!("{mode} {id}")),
            "D" => (FileChange::Deleted, String::new()),
            _ => (FileChange::Modified, format!("{mode} {id}")),
        };
        let count = lines.get(path).copied().flatten();
        files.push(Change { path: path.to_vec(), change, content, lines: count });
    }
    Ok(files)
}

/// What the guard finds in some files of a patch without context.
fn traces<'a>(files: impl Iterator<Item = &'a Change>, patch: &[u8]) -> Vec<Trace> {
    let added = added_lines(&String::from_utf8_lossy(patch));
    let none = vec![];
    let traces = files.flat_map(|file| {
        let name = file.name();
        let lines = added.get(&name).unwrap_or(&none);
        guard::in_file(&name, file.change == FileChange::Added, lines.iter().map(String::as_str))
    });
    traces.collect()
}

/// For the user, and how many more there are.
fn listed(all: &[Change], base: &Base) -> (Vec<ChangedFile>, usize) {
    let mut files: Vec<_> = all
        .iter()
        .map(|file| {
            let path = file.name();
            let before = match base.changed.get(&path) {
                None => Before::No,
                Some(content) if *content == file.content => Before::Yes,
                Some(_) => Before::Partly,
            };
            ChangedFile { path, change: file.change, lines: file.lines, before }
        })
        .collect();
    // Those that need attention must not be the ones that are missing.
    files.sort_by_key(|file| match file.before {
        Before::Yes => 0,
        Before::Partly => 1,
        Before::No => 2,
    });
    let more = files.len().saturating_sub(FILES_MAX);
    files.truncate(FILES_MAX);
    (files, more)
}

fn cut(mut patch: String) -> String {
    if patch.len() > PATCH_MAX {
        patch.truncate(patch.floor_char_boundary(PATCH_MAX));
        patch.push_str("\n… it is too long to show the rest");
    }
    patch
}

/// The lines that a patch without context adds to each file.
fn added_lines(patch: &str) -> BTreeMap<String, Vec<String>> {
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut file = None;
    let mut left = 0;
    for line in patch.lines() {
        if left > 0 {
            if let Some(text) = line.strip_prefix('+') {
                left -= 1;
                if let Some(file) = &file {
                    files.entry(String::clone(file)).or_default().push(text.to_owned());
                }
            }
        } else if let Some(name) = line.strip_prefix("+++ ") {
            // Names with spaces end in a tab, and odd ones have quotes.
            let name = name.trim_end_matches('\t').trim_matches('"');
            file = name.strip_prefix("b/").map(str::to_owned);
        } else if let Some(hunk) = line.strip_prefix("@@ ") {
            // "-1,2 +3,4 @@"
            let added = hunk.split(' ').nth(1).unwrap_or_default();
            left = added.split_once(',').map_or(Ok(1), |(_, count)| count.parse()).unwrap_or(0);
        }
    }
    files
}

fn list<'a>(paths: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
    paths.flat_map(|path| path.iter().copied().chain([0])).collect()
}

fn checked_in(mut command: Command, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    command.args(args);
    checked(command, input, TIMEOUT)
}

/// What it prints, or why it failed.
fn checked(command: Command, input: &[u8], limit: Duration) -> Result<Vec<u8>> {
    let output = run(command, input, limit)?;
    if output.ok {
        return Ok(output.stdout);
    }
    // Hooks print there too, and the last lines say what went wrong.
    let error = if output.stderr.trim().is_empty() {
        String::from_utf8_lossy(&output.stdout).into_owned()
    } else {
        output.stderr
    };
    let lines: Vec<_> = error.trim().lines().collect();
    bail!("git failed: {}", lines[lines.len().saturating_sub(20)..].join("\n"))
}

/// Git reads all the worktrees of a repository for many things, and fails if
/// one of them is being made at that moment, by us or by anybody. It is a
/// matter of waiting. `work` must be fine to do again.
fn settled<T>(work: impl Fn() -> Result<T>) -> Result<T> {
    let end = Instant::now() + HALF_MADE;
    loop {
        let done = work();
        match &done {
            // The name of the file is the same in all languages.
            Err(e) if format!("{e:#}").contains("/commondir") && Instant::now() < end => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => return done,
        }
    }
}

/// Through files: something that a hook leaves running would keep a pipe open.
fn run(mut command: Command, input: &[u8], limit: Duration) -> Result<Output> {
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input)?;
    stdin.seek(SeekFrom::Start(0))?;
    let (mut stdout, mut stderr) = (tempfile::tempfile()?, tempfile::tempfile()?);
    command.stdin(stdin).stdout(Stdio::from(stdout.try_clone()?)).stderr(Stdio::from(stderr.try_clone()?));
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().context("running git")?;
    let end = Instant::now() + limit;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= end {
            #[cfg(unix)]
            // SAFETY: a plain system call, on the group that we made for it.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL)
            };
            let _ = child.kill();
            let _ = child.wait();
            let name = command.get_args().nth(5).unwrap_or(OsStr::new("")).to_string_lossy().into_owned();
            bail!("git {name} did not end after {} seconds", limit.as_secs());
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    let read = |file: &mut File| -> Result<Vec<u8>> {
        let mut bytes = vec![];
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let stderr = String::from_utf8_lossy(&read(&mut stderr)?).into_owned();
    Ok(Output { ok: status.success(), stdout: read(&mut stdout)?, stderr })
}

#[cfg(all(test, unix))]
#[path = "git_tests.rs"]
mod tests;
