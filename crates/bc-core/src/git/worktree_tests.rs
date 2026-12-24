use std::fs;

use super::*;
use crate::git::tests::Test;

impl Test {
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join("trees").join(name)
    }

    fn head(&self) -> String {
        self.git.head(&self.root()).unwrap().unwrap()
    }

    /// A worktree on `wip/<name>` with a commit that writes a file.
    fn stage(&self, name: &str, file: &str, text: &str) -> (PathBuf, String) {
        let (path, branch) = (self.at(name), format!("wip/{name}"));
        self.git.add_worktree(&self.root(), &path, &branch, &self.head()).unwrap();
        (path.clone(), self.commit_in(&path, file, text, &format!("feat: {name}")))
    }

    fn commit_in(&self, tree: &Path, file: &str, text: &str, message: &str) -> String {
        fs::write(tree.join(file), text).unwrap();
        self.git.text(tree, &["add", "-A"]).unwrap();
        self.git.text(tree, &["commit", "-q", "-m", message]).unwrap();
        self.git.head(tree).unwrap().unwrap()
    }

    fn message(&self, commit: &str) -> String {
        self.git(&["log", "-1", "--format=%B", commit])
    }

    fn read(&self, tree: &Path, file: &str) -> String {
        fs::read_to_string(tree.join(file)).unwrap()
    }
}

#[test]
fn a_worktree_comes_and_goes_without_a_trace() {
    let t = Test::new();
    let (root, head) = (t.root(), t.head());
    let path = t.at("m9/api");
    t.git.add_worktree(&root, &path, "wip/m9-api", &head).unwrap();
    assert_eq!(t.git.branch(&path).unwrap().as_deref(), Some("wip/m9-api"));
    assert_eq!(
        t.git.checkout(&root, "wip/m9-api").unwrap().unwrap().canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    // One that was half made is made again.
    fs::remove_file(path.join(".git")).unwrap();
    t.git.add_worktree(&root, &path, "wip/m9-api", &head).unwrap();
    assert!(!t.git.is_dirty(&path).unwrap());
    fs::write(path.join("new"), "x").unwrap();
    assert!(t.git.is_dirty(&path).unwrap());

    // Not if somebody worked on the branch.
    let tip = t.commit_in(&path, "c", "x", "feat: c");
    let error = t.git.add_worktree(&root, &path, "wip/m9-api", &head).unwrap_err();
    assert!(error.to_string().contains("already a branch"), "{error}");
    assert_eq!(t.git.tip(&root, "wip/m9-api").unwrap(), Some(tip));

    t.git.discard_worktree(&root, &path).unwrap();
    t.git.discard_worktree(&root, &path).unwrap();
    t.git.delete_branch(&root, "wip/m9-api").unwrap();
    assert_eq!((t.git(&["branch", "-a"]).as_str(), t.git.worktrees(&root).unwrap().len()), ("* main", 1));
    assert!(
        !root.join(".git/worktrees").exists()
            || root.join(".git/worktrees").read_dir().unwrap().next().is_none()
    );
}

/// Git writes the files of a new worktree one by one, and its other commands
/// fail if they read them in between.
#[test]
fn waits_for_a_worktree_that_is_being_made() {
    let t = Test::new();
    let (root, head) = (t.root(), t.head());
    t.git.add_worktree(&root, &t.at("one"), "wip/one", &head).unwrap();
    let half = root.join(".git/worktrees/one/commondir");
    let whole = fs::read(&half).unwrap();
    fs::write(&half, "").unwrap();
    let list = t.git.command(&root).args(["worktree", "list"]).output().unwrap();
    assert!(!list.status.success(), "git does not mind any more: this is not needed");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            fs::write(&half, &whole).unwrap();
        });
        t.git.add_worktree(&root, &t.at("two"), "wip/two", &head).unwrap();
    });
    assert_eq!(t.git.worktrees(&root).unwrap().len(), 3);
    // Not for ever.
    fs::write(&half, "").unwrap();
    let error = t.git.worktrees(&root).unwrap_err().to_string();
    assert!(error.contains("commondir"), "{error}");
}

#[test]
fn merges_say_what_they_bring() {
    let t = Test::new();
    let (_, one) = t.stage("one", "one.txt", "1\n");
    let (two, _) = t.stage("two", "two.txt", "2\n");
    // Also if the user wants more in them.
    t.git(&["config", "merge.log", "true"]);
    assert_eq!(t.git.merge(&two, &one, "Merge feat: one").unwrap(), Merged::Done);
    let head = t.git.head(&two).unwrap().unwrap();
    assert_eq!(t.message(&head), "Merge feat: one");
    assert_eq!(t.git.merge(&two, &one, "Merge feat: one").unwrap(), Merged::Nothing);
    assert_eq!(t.git.head(&two).unwrap(), Some(head.clone()));
    assert!(t.git.is_ancestor(&two, &one, &head).unwrap() && !t.git.is_ancestor(&two, &head, &one).unwrap());
    let commits = t.git.commits(&t.root(), Some(&t.head()), &head).unwrap();
    let titles: Vec<_> = commits.iter().map(|commit| commit.title.as_str()).collect();
    assert_eq!((titles.len(), titles[2], commits[2].id == head), (3, "Merge feat: one", true));
    assert_eq!(t.git.messages(&t.root(), Some(&one), &head).unwrap(), ["feat: two\n", "Merge feat: one\n"]);
    let files = t.git.files(&t.root(), &t.head(), &head).unwrap().0;
    assert_eq!(files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["one.txt", "two.txt"]);
    assert!(t.git.patch(&t.root(), &t.head(), &head, Some("one.txt")).unwrap().contains("+1"));
}

#[test]
fn a_conflict_waits_until_its_marks_are_gone() {
    let t = Test::new();
    let (_, one) = t.stage("one", "a.txt", "from one\n");
    let (two, before) = t.stage("two", "a.txt", "from two\n");
    let files = vec![Conflict { path: "a.txt".into(), marks: true }];
    assert_eq!(t.git.merge(&two, &one, "Merge feat: one").unwrap(), Merged::Conflicts(files.clone()));
    assert_eq!(t.git.merging(&two).unwrap(), Some(one.clone()));
    assert_eq!(t.git.unsolved(&two, &files).unwrap(), ["a.txt"]);
    // Adding it does not solve it.
    t.git.text(&two, &["add", "a.txt"]).unwrap();
    assert_eq!(t.git.unsolved(&two, &files).unwrap(), ["a.txt"]);

    fs::write(two.join("junk"), "x").unwrap();
    t.git.reset(&two).unwrap();
    t.git.reset(&two).unwrap();
    assert!(!two.join("junk").exists());
    assert_eq!((t.read(&two, "a.txt"), t.git.merging(&two).unwrap()), ("from two\n".into(), None));
    assert!(t.git.finish_merge(&two, "x").unwrap_err().to_string().contains("no merge to finish"));

    t.git.merge(&two, &one, "Merge feat: one").unwrap();
    fs::write(two.join("a.txt"), "from both\n").unwrap();
    assert_eq!(t.git.unsolved(&two, &files).unwrap(), [""; 0]);
    let made = t.git.finish_merge(&two, "Merge feat: one").unwrap();
    assert_eq!(t.message(&made), "Merge feat: one");
    assert!(
        t.git.is_ancestor(&two, &one, &made).unwrap() && t.git.is_ancestor(&two, &before, &made).unwrap()
    );
}

#[test]
fn a_file_that_one_side_removed_is_a_conflict_too() {
    let t = Test::new();
    let (one, _) = t.stage("one", "one.txt", "x");
    fs::remove_file(one.join("a.txt")).unwrap();
    let one = t.commit_in(&one, "one.txt", "y", "feat: without a");
    let (two, _) = t.stage("two", "a.txt", "from two\n");
    let files = vec![Conflict { path: "a.txt".into(), marks: false }];
    assert_eq!(t.git.merge(&two, &one, "m").unwrap(), Merged::Conflicts(files.clone()));
    assert_eq!(t.git.unsolved(&two, &files).unwrap(), ["a.txt"]);
    fs::remove_file(two.join("a.txt")).unwrap();
    assert_eq!(t.git.unsolved(&two, &files).unwrap(), [""; 0]);
    t.git.finish_merge(&two, "m").unwrap();
    assert!(!two.join("a.txt").exists());
}

#[test]
fn the_branch_of_the_user_moves_with_their_files() {
    let t = Test::new();
    let (root, from) = (t.root(), t.head());
    let (_, to) = t.stage("one", "a.txt", "new\n");
    // Changes in other files stay, ours don't go over theirs.
    t.write("b.txt", "mine\n");
    assert_eq!(t.git.in_the_way(&root, "main", &to).unwrap(), None);
    t.write("a.txt", "mine\n");
    assert_eq!(t.git.in_the_way(&root, "main", &to).unwrap().as_deref(), Some("a.txt"));
    assert!(t.git.advance(&root, "main", Some(&from), &to).is_err());
    assert_eq!((t.head(), t.read(&root, "a.txt")), (from.clone(), "mine\n".into()));

    t.write("a.txt", "one\n");
    t.git.advance(&root, "main", Some(&from), &to).unwrap();
    t.git.advance(&root, "main", Some(&from), &to).unwrap();
    assert_eq!(
        (t.head(), t.read(&root, "a.txt"), t.read(&root, "b.txt")),
        (to.clone(), "new\n".into(), "mine\n".into())
    );

    t.git.take_back(&root, "main", Some(&from), &to).unwrap();
    assert_eq!(
        (t.head(), t.read(&root, "a.txt"), t.read(&root, "b.txt")),
        (from.clone(), "one\n".into(), "mine\n".into())
    );
    let later = t.commit("mine", &[]).unwrap();
    t.git.take_back(&root, "main", Some(&from), &to).unwrap();
    assert_eq!(t.head(), later, "not over what came later");
    let moved = t.git.advance(&root, "main", Some(&from), &to).unwrap_err();
    assert!(moved.to_string().contains("moved meanwhile"));
}

/// Git changes the files before the branch, and a hook can refuse the latter.
#[test]
fn a_branch_that_does_not_move_leaves_the_files_as_they_were() {
    use std::os::unix::fs::PermissionsExt;
    let t = Test::new();
    let (root, from) = (t.root(), t.head());
    let (tree, _) = t.stage("one", "a.txt", "new\n");
    let to = t.commit_in(&tree, "c.txt", "new\n", "feat: two");
    t.write("b.txt", "mine\n");
    let hook = root.join(".git/hooks/reference-transaction");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\n[ \"$1\" = prepared ] && grep -q refs/heads/main && exit 1\nexit 0\n")
        .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(t.git.advance(&root, "main", Some(&from), &to).is_err());
    assert_eq!((t.head(), t.read(&root, "a.txt")), (from, "one\n".into()));
    assert!(!root.join("c.txt").exists());
    assert_eq!(t.git(&["status", "--porcelain"]), " M b.txt");
}

#[test]
fn a_new_file_of_the_user_is_in_the_way_too() {
    let t = Test::new();
    let (_, to) = t.stage("one", "one.txt", "ours\n");
    t.write("one.txt", "mine\n");
    assert_eq!(t.git.in_the_way(&t.root(), "main", &to).unwrap().as_deref(), Some("one.txt"));
    assert!(t.git.advance(&t.root(), "main", Some(&t.head()), &to).is_err());
    assert_eq!(t.read(&t.root(), "one.txt"), "mine\n");
}

#[test]
fn only_some_of_many_files_in_the_way_are_named() {
    let t = Test::new();
    let (tree, _) = t.stage("one", "0.txt", "ours\n");
    let mut to = String::new();
    for n in 1..7 {
        to = t.commit_in(&tree, &format!("{n}.txt"), "ours\n", "feat: more");
    }
    (0..7).for_each(|n| t.write(&format!("{n}.txt"), "mine\n"));
    let problem = t.git.in_the_way(&t.root(), "main", &to).unwrap().unwrap();
    assert_eq!(problem, "0.txt, 1.txt, 2.txt, 3.txt, 4.txt and 2 more");
}

#[test]
fn a_branch_that_nobody_has_checked_out() {
    let t = Test::new();
    let (root, from) = (t.root(), t.head());
    let (_, to) = t.stage("one", "a.txt", "new\n");
    t.write("a.txt", "mine\n");
    assert_eq!(t.git.in_the_way(&root, "feat/x", &to).unwrap(), None);
    t.git.advance(&root, "feat/x", None, &to).unwrap();
    assert_eq!(t.git.tip(&root, "feat/x").unwrap(), Some(to.clone()));
    t.git.take_back(&root, "feat/x", None, &to).unwrap();
    assert_eq!(t.git.tip(&root, "feat/x").unwrap(), None);
    t.git(&["branch", "next"]);
    t.git.advance(&root, "next", Some(&from), &to).unwrap();
    t.git.take_back(&root, "next", Some(&from), &to).unwrap();
    assert_eq!(t.git.tip(&root, "next").unwrap(), Some(from));
}

#[test]
fn a_merge_of_the_user_is_in_the_way() {
    let t = Test::new();
    let (_, one) = t.stage("one", "one.txt", "1\n");
    let (_, two) = t.stage("two", "two.txt", "2\n");
    t.git(&["merge", "-q", "--no-commit", "--no-ff", &two]);
    let problem = t.git.in_the_way(&t.root(), "main", &one).unwrap().unwrap();
    assert!(problem.contains("a merge is not finished"), "{problem}");
}

#[test]
fn commits_that_nothing_else_has() {
    let t = Test::new();
    let (_, one) = t.stage("one", "one.txt", "1\n");
    let ours = ["wip/one".to_owned()];
    assert!(!t.git.is_elsewhere(&t.root(), &one, &ours).unwrap());
    assert!(t.git.is_elsewhere(&t.root(), &one, &[]).unwrap());
    t.git(&["branch", "kept", &one]);
    assert!(t.git.is_elsewhere(&t.root(), &one, &ours).unwrap());
}

#[test]
fn names_that_cannot_live_together() {
    assert!(collide("wip/a", "wip/A") && collide("wip", "wip/a") && collide("wip/a/b", "wip/a"));
    assert!(!collide("wip/a", "wip/ab") && !collide("wip-a", "wip/a"));
    let t = Test::new();
    t.git(&["update-ref", "refs/remotes/origin/feat/x", "HEAD"]);
    assert_eq!(t.git.branches(&t.root()).unwrap(), ["main", "feat/x"]);
}
