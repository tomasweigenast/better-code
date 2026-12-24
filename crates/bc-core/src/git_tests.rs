use std::fs;

use bc_proto::{Folder, TracePlace};

use super::*;

/// A repository with `a.txt` and `b.txt` committed, whose git ignores the
/// configuration of this computer.
pub(super) struct Test {
    pub dir: TempDir,
    pub git: Git,
}

impl Test {
    pub fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let env = [
            ("PATH", std::env::var("PATH").unwrap()),
            ("HOME", dir.path().display().to_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_AUTHOR_NAME", "Ana".into()),
            ("GIT_AUTHOR_EMAIL", "ana@example.com".into()),
            ("GIT_COMMITTER_NAME", "Ana".into()),
            ("GIT_COMMITTER_EMAIL", "ana@example.com".into()),
        ];
        let git = Git { env: env.map(|(name, value)| (name.to_owned(), value)).to_vec() };
        let test = Self { dir, git };
        fs::create_dir(test.root()).unwrap();
        test.git(&["init", "-q", "-b", "main"]);
        test
    }

    pub fn new() -> Self {
        let test = Self::empty();
        test.write("a.txt", "one\n");
        test.write("b.txt", "one\n");
        test.git(&["add", "-A"]);
        test.git(&["commit", "-q", "-m", "first"]);
        test
    }

    pub fn root(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    pub fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    pub fn git(&self, args: &[&str]) -> String {
        self.git.text(&self.root(), args).unwrap()
    }

    pub fn changes(&self) -> Changes {
        self.git.changes(&self.root()).unwrap()
    }

    pub fn files(&self, base: &Base) -> Vec<(String, FileChange, Before)> {
        self.changes().files(base).0.into_iter().map(|file| (file.path, file.change, file.before)).collect()
    }

    pub fn commit(&self, message: &str, leave_out: &[&str]) -> Result<String> {
        let leave_out = leave_out.iter().map(|name| (*name).to_owned()).collect();
        let commit = RepoCommit { root: self.root(), message: message.into(), leave_out };
        self.git.commit(&self.changes(), &commit)
    }

    pub fn hook(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.root().join(".git/hooks").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn file(path: &str, change: FileChange, before: Before) -> (String, FileChange, Before) {
    (path.into(), change, before)
}

#[test]
fn tells_what_changed_since_the_task_started() {
    let t = Test::new();
    assert_eq!(t.files(&Base::default()), []);
    t.write("a.txt", "one\ntwo\n");
    t.write("old ñ.txt", "x");
    fs::remove_file(t.root().join("b.txt")).unwrap();
    let base = t.git.base(&t.root()).unwrap();
    assert_eq!(base.head, t.git.head(&t.root()).unwrap());

    t.write("a.txt", "one\ntwo\nthree\n");
    t.write("sub/new.txt", "1\n2\n");
    assert_eq!(
        t.files(&base),
        [
            file("b.txt", FileChange::Deleted, Before::Yes),
            file("old ñ.txt", FileChange::Added, Before::Yes),
            file("a.txt", FileChange::Modified, Before::Partly),
            file("sub/new.txt", FileChange::Added, Before::No),
        ]
    );
    let (files, more) = t.changes().files(&Base::default());
    assert_eq!((files[0].path.as_str(), files[0].before, more), ("a.txt", Before::No, 0));
    assert_eq!(files[0].lines, Some(LineCount { added: 2, removed: 0 }));
    t.write("image", "\0\0");
    assert!(t.changes().files(&base).0.iter().any(|file| file.path == "image" && file.lines.is_none()));
}

#[test]
fn the_patch_of_what_is_committed_has_no_file_that_is_left_out() {
    let t = Test::new();
    t.write("a.txt", "changed\n");
    t.write("[b].txt", "new\n");
    let changes = t.changes();
    let patch = changes.patch_without(&["a.txt".into()]).unwrap();
    assert!(patch.contains("+new") && !patch.contains("+changed"), "{patch}");
    let all = ["a.txt".to_owned(), "[b].txt".to_owned()];
    assert_eq!(changes.patch_without(&all).unwrap(), "");
    assert_eq!(changes.patch_without(&[]).unwrap(), changes.patch(None).unwrap());
}

#[test]
fn looking_leaves_nothing_in_the_repository() {
    let t = Test::new();
    t.write("a.txt", "staged\n");
    t.git(&["add", "a.txt"]);
    t.write("a.txt", "changed\n");
    t.write("new.txt", "new\n");
    let state =
        || (t.git(&["status", "--porcelain"]), t.git(&["count-objects"]), t.git(&["diff", "--cached"]));
    let before = state();
    let changes = t.changes();
    assert!(changes.patch(None).unwrap().contains("+changed"));
    let patch = changes.patch(Some("new.txt")).unwrap();
    assert!(patch.contains("+new") && !patch.contains("changed"), "{patch}");
    changes.traces(&[]).unwrap();
    let place = changes.dir.path().to_owned();
    drop(changes);
    assert_eq!(state(), before);
    assert!(!place.exists());
}

#[test]
fn the_fingerprint_changes_with_the_files() {
    let t = Test::new();
    let clean = t.changes().fingerprint();
    t.write("a.txt", "x");
    let changed = t.changes().fingerprint();
    assert_ne!(clean, changed);
    assert_eq!(changed, t.changes().fingerprint());
    t.write("a.txt", "one\n");
    assert_eq!(clean, t.changes().fingerprint());
    t.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    assert_ne!(clean, t.changes().fingerprint());
}

#[test]
fn ignored_files_and_repositories_inside_are_not_changes() {
    let t = Test::new();
    t.write(".gitignore", "secret\n");
    t.write("secret", "x");
    t.write("inside/file", "x");
    t.git.text(&t.root().join("inside"), &["init", "-q"]).unwrap();
    assert_eq!(t.files(&Base::default()), [file(".gitignore", FileChange::Added, Before::No)]);
}

#[test]
fn commits_only_what_was_chosen() {
    let t = Test::new();
    t.write("a.txt", "changed\n");
    t.write("b.txt", "staged\n");
    t.git(&["add", "b.txt"]);
    t.write("new [1].txt", "new\n");
    t.write("other.txt", "other\n");
    fs::create_dir(t.root().join("odd")).unwrap();
    t.write("odd/-n.txt", "x\n");
    let id = t.commit("feat: change it\n\n# Not a comment\n", &["b.txt", "other.txt"]).unwrap();
    assert_eq!(t.git(&["rev-parse", "HEAD"]), id);
    assert_eq!(t.git(&["log", "-1", "--format=%B|%an"]), "feat: change it\n\n# Not a comment\n|Ana");
    assert_eq!(t.git(&["show", "--format=", "--name-only", "HEAD"]), "a.txt\nnew [1].txt\nodd/-n.txt");
    assert_eq!(t.git(&["status", "--porcelain"]), "M  b.txt\n?? other.txt", "the rest is as it was");
    fs::remove_file(t.root().join("a.txt")).unwrap();
    t.commit("chore: remove it", &["b.txt", "other.txt"]).unwrap();
    assert_eq!(t.git(&["ls-files"]), "b.txt\nnew [1].txt\nodd/-n.txt");
    let nothing = t.commit("x", &["b.txt", "other.txt"]).unwrap_err().to_string();
    assert_eq!(nothing, "there is nothing to commit");
}

#[test]
fn the_first_commit() {
    let t = Test::empty();
    assert_eq!(
        (t.git.head(&t.root()).unwrap(), t.git.branch(&t.root()).unwrap()),
        (None, Some("main".into()))
    );
    t.write("a.txt", "a\n");
    t.write("b.txt", "b\n");
    let base = t.git.base(&t.root()).unwrap();
    assert_eq!((base.head, base.changed.len()), (None, 2));
    assert!(t.changes().patch(None).unwrap().contains("+a"));
    let id = t.commit("feat: start", &["b.txt"]).unwrap();
    assert_eq!(t.git(&["status", "--porcelain"]), "?? b.txt");
    assert_eq!(t.git.was_committed(&t.root(), None, "feat: start").unwrap(), Some(id));
    assert_eq!(t.git.made(&t.root(), None).unwrap(), ["feat: start"]);
    assert_eq!(EMPTY_TREE, t.git(&["hash-object", "-t", "tree", "/dev/null"]));
}

#[test]
fn a_hook_can_refuse_the_commit() {
    let t = Test::new();
    t.hook("pre-commit", "echo checking; echo 'lint: a.txt is wrong' >&2; exit 1");
    t.write("a.txt", "x\n");
    t.write("new.txt", "x\n");
    let before = t.git(&["rev-parse", "HEAD"]);
    let error = t.commit("feat: x", &[]).unwrap_err().to_string();
    assert!(error.contains("lint: a.txt is wrong"), "{error}");
    assert_eq!(t.git(&["rev-parse", "HEAD"]), before);
    assert_eq!(t.git(&["status", "--porcelain"]), " M a.txt\n?? new.txt", "as it was");
    // Something that it leaves running delays nobody.
    t.hook("pre-commit", "sleep 30 &");
    let start = Instant::now();
    t.commit("feat: x", &[]).unwrap();
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn hooks_know_nothing_about_us() {
    let t = Test::new();
    t.hook("post-commit", "env > \"$HOME/env\"");
    t.write("a.txt", "x\n");
    t.commit("feat: x", &[]).unwrap();
    let env = fs::read_to_string(t.dir.path().join("env")).unwrap();
    assert!(env.contains("GIT_AUTHOR_NAME=Ana") && !env.contains("BC_"), "{env}");
}

#[test]
fn recognizes_a_commit_that_was_being_made() {
    let t = Test::new();
    let before = t.git.head(&t.root()).unwrap();
    let was = |message| t.git.was_committed(&t.root(), before.as_deref(), message).unwrap();
    t.write("a.txt", "x\n");
    assert_eq!(was("feat: x"), None);
    let id = t.commit("feat: x\n\nbody", &[]).unwrap();
    assert_eq!(was("feat: x\n\nbody"), Some(id));
    assert_eq!(was("feat: another"), None);
    assert_eq!(t.git.made(&t.root(), before.as_deref()).unwrap(), ["feat: x\n\nbody"]);
    t.write("a.txt", "y\n");
    t.commit("feat: x", &[]).unwrap();
    assert_eq!(was("feat: x"), None, "it is not the first one after it");
}

#[test]
fn waits_for_another_git() {
    let t = Test::new();
    let lock = t.root().join(".git/index.lock");
    t.git.wait_unlocked(&t.root(), Duration::ZERO).unwrap();
    fs::write(&lock, "").unwrap();
    assert!(
        t.git
            .wait_unlocked(&t.root(), Duration::from_millis(1))
            .unwrap_err()
            .to_string()
            .contains("index.lock")
    );
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        fs::remove_file(lock).unwrap();
    });
    t.git.wait_unlocked(&t.root(), Duration::from_secs(10)).unwrap();
    release.join().unwrap();
}

#[test]
fn finds_traces_only_in_what_is_new_and_chosen() {
    let t = Test::new();
    t.write("a.txt", "one\nBC_HOME is old\n");
    t.git(&["commit", "-qam", "x"]);
    t.write("a.txt", "zero\nBC_HOME is old\nfine\n");
    t.write("b.txt", "one\n+++ b/x\nrun bcode note add\n");
    t.write("bcode/x y.txt", "BC_RUN\n");
    let traces = |leave_out: &[&str]| {
        let leave_out: Vec<_> = leave_out.iter().map(|name| (*name).to_owned()).collect();
        t.changes().traces(&leave_out).unwrap()
    };
    let trace = |file: &str, text: &str| Trace { place: TracePlace::File(file.into()), text: text.into() };
    let inside = [trace("bcode/x y.txt", "bcode/x"), trace("bcode/x y.txt", "BC_RUN")];
    assert_eq!(traces(&["b.txt"]), inside);
    assert_eq!(traces(&["bcode/x y.txt"]), [trace("b.txt", "bcode note")]);
}

#[test]
fn the_repositories_of_a_project() {
    let dir = tempfile::tempdir().unwrap();
    let folder = |id, alias: &str, path: &str| {
        let path = dir.path().join(path);
        fs::create_dir_all(&path).unwrap();
        Folder { id, alias: alias.into(), path, repo: None, primary: id == 1 }
    };
    let folders = vec![
        folder(1, "front", "shop/web"),
        folder(2, "back", "shop/api"),
        folder(3, "Tools", "tools"),
        folder(4, "docs", "docs"),
        folder(5, "x", "other/shop/x"),
    ];
    for repo in ["shop", "tools", "other/shop"] {
        fs::create_dir(dir.path().join(repo).join(".git")).unwrap();
    }
    let project = Project { id: 1, name: "p".into(), folders, config: Default::default(), created_at: 0 };
    let names: Vec<_> = repos(&project).into_iter().map(|repo| repo.name).collect();
    assert_eq!(names, ["shop", "Tools", "shop-2"], "one for the folders in the same one");
}
