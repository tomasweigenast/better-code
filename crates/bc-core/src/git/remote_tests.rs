use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;
use crate::git::tests::Test;

impl Test {
    /// Adds a remote that is a repository here.
    fn remote(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(format!("{name}.git"));
        self.git(&["init", "-q", "--bare", "-b", "main", path.to_str().unwrap()]);
        self.git(&["remote", "add", name, path.to_str().unwrap()]);
        path
    }

    /// A `gh` that keeps what it was told, and knows the pull requests that it opened.
    fn with_gh(&mut self) -> PathBuf {
        let bin = self.dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let script = format!(
            r#"#!/bin/sh
cd '{}'
echo "$*" >> gh.log
case "$2" in
list) if [ -f opened ]; then echo '[{{"url":"https://example.com/pr/7"}}]'; else echo '[]'; fi ;;
create) touch opened; for file; do :; done; cp "$file" body; echo "Creating it"; echo "https://example.com/pr/7" ;;
esac
"#,
            self.dir.path().display()
        );
        fs::write(bin.join("gh"), script).unwrap();
        fs::set_permissions(bin.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
        for (name, value) in &mut self.git.env {
            if name == "PATH" {
                *value = format!("{}:{value}", bin.display());
            }
        }
        self.dir.path().to_owned()
    }
}

#[test]
fn the_remote_of_a_branch() {
    let t = Test::new();
    let of = |branch, like| t.git.remote(&t.root(), branch, like);
    assert!(of("main", None).unwrap_err().to_string().contains("no remote"));
    t.remote("one");
    assert_eq!(of("main", None).unwrap(), "one");
    t.remote("two");
    assert!(of("main", None).unwrap_err().to_string().contains("one, two"));
    t.git(&["config", "branch.main.remote", "two"]);
    assert_eq!(
        (of("main", None).unwrap(), of("feat/x", Some("main")).unwrap()),
        ("two".into(), "two".into())
    );
    t.git(&["config", "remote.pushDefault", "one"]);
    assert_eq!(of("main", None).unwrap(), "one");
}

#[test]
fn a_branch_is_pushed_once() {
    let t = Test::new();
    let remote = t.remote("origin");
    let pushed = remote.join("pushed");
    let hook = remote.join("hooks/post-receive");
    fs::write(&hook, format!("#!/bin/sh\necho x >> '{}'\n", pushed.display())).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    t.git(&["branch", "feat/x"]);
    assert_eq!(t.git.remote_tip(&t.root(), "origin", "feat/x").unwrap(), None);
    for _ in 0..2 {
        t.git.push(&t.root(), "origin", "feat/x").unwrap();
    }
    assert_eq!(
        t.git.remote_tip(&t.root(), "origin", "feat/x").unwrap(),
        t.git.tip(&t.root(), "feat/x").unwrap()
    );
    assert_eq!(fs::read_to_string(&pushed).unwrap(), "x\n");
    assert_eq!(t.git(&["config", "branch.feat/x.merge"]), "refs/heads/feat/x");
    assert!(t.git.push(&t.root(), "origin", "nope").unwrap_err().to_string().contains("no branch"));
}

#[test]
fn a_pull_request_is_opened_once() {
    let mut t = Test::new();
    let dir = t.with_gh();
    let new = PullRequest { branch: "feat/x", base: "main", title: "Tokens", body: "- feat: tokens\n" };
    for _ in 0..2 {
        assert_eq!(t.git.open_pull_request(&t.root(), &new).unwrap(), "https://example.com/pr/7");
    }
    let log = fs::read_to_string(dir.join("gh.log")).unwrap();
    assert_eq!(log.matches("pr create --head feat/x --base main --title Tokens").count(), 1, "{log}");
    assert_eq!(fs::read_to_string(dir.join("body")).unwrap(), "- feat: tokens\n");
}
