//! A plan of two repositories from the command line, with the real core, which
//! is killed in every state. Claude and `gh` are scripts, and the remotes are
//! directories.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::fake::{bc, home, stderr, stdout};

const LIMIT: Duration = Duration::from_secs(90);

/// Kills the core with `crash <when>`, once for each.
const CRASH: &str = r#"
crash() {
  mkdir "HOME/crashed/$1" 2>/dev/null || return 0
  kill -9 "$(BC core status | sed -n 's/^pid *//p')"
}
"#;

/// What each agent does, told by its role and its brief.
const CLAUDE: &str = r#"
brief=$(cat)
# The core was killed before it sent it: this one is not an agent of anybody.
[ -n "$brief" ] || exit 1
exec 2>> HOME/errors
case "$BC_ROLE" in
implement)
  case "$brief" in
  *DO-TYPES*) echo api > types.txt; echo web > ../web/types.txt ;;
  *DO-ENDPOINT*) crash work; printf 'one\nendpoint\nthree\n' > old.txt ;;
  *DO-FILTER*) printf 'one\nfilter\nthree\n' > old.txt ;;
  *DO-PAGE*) echo page > page.txt ;;
  esac
  bcode ready "did it" >/dev/null ;;
merge)
  case "$(bcode ask 'Which one?' -o both -o one --recommended 1)" in
  *both*) printf 'one\nendpoint\nfilter\nthree\n' > old.txt; crash conflict ;;
  esac ;;
tests)
  bcode diff >/dev/null
  case "$PWD" in */_end/*) crash tests ;; esac
  bcode result ok "they pass" >/dev/null ;;
esac
echo '{"type":"result","result":"done"}'
"#;

/// Of both repositories. Git says each change of a branch to it.
const HOOK: &str = r#"
[ "$1" = committed ] || exit 0
while read -r old new ref; do
  case "$ref $new $PWD" in
  HEAD*/_end/*) crash merge ;;
  refs/heads/wip/*" 0000000"*) crash clean ;;
  refs/heads/wip/*) case "$old" in 0000000*) crash prepare ;; *) crash commit ;; esac ;;
  "refs/heads/TARGET "*) echo "NAME" >> HOME/moved; crash integrate ;;
  esac
done
exit 0
"#;

const GH: &str = r#"
name=$(basename "$(git remote get-url origin)" .git)
case "$1 $2" in
"pr list") cat "HOME/pr-$name" 2>/dev/null || echo "[]" ;;
"pr create")
  echo "$name" >> HOME/created
  echo "[{\"url\":\"https://example.com/$name/1\",\"state\":\"OPEN\"}]" > "HOME/pr-$name"
  crash pr
  echo "https://example.com/$name/1" ;;
esac
"#;

const PLAN: &str = "
name: orders
title: Order history
defaults: {executor: headless, checks: []}
stages:
  - {id: types, prompt: DO-TYPES, folders: [api, web], commit: {messages: {api: 'feat: api types', web: 'feat: web types'}}}
  - {id: endpoint, prompt: DO-ENDPOINT, depends_on: [types], commit: {message: 'feat: endpoint'}}
  - {id: filter, prompt: DO-FILTER, depends_on: [types], commit: {message: 'feat: filter'}}
  - {id: page, prompt: DO-PAGE, folders: [web], depends_on: [types], commit: {message: 'feat: page'}}
";

struct Run {
    home: TempDir,
}

impl Run {
    fn new(target: &str) -> Self {
        let run = Self { home: home() };
        for dir in ["bin", "crashed", "claude"] {
            fs::create_dir(run.path(dir)).unwrap();
        }
        // Without the configuration of whoever runs the tests.
        run.script("bin/shell", "shift 2; exec /bin/sh \"$@\"");
        run.script("bin/claude", CLAUDE);
        run.script("bin/gh", GH);
        for repo in ["api", "web"] {
            let bare = format!("{repo}.git");
            run.git(".", &["init", "-q", "--bare", "-b", "main", &bare]);
            run.git(".", &["init", "-q", "-b", "main", repo]);
            run.git(repo, &["config", "user.name", "Ana"]);
            run.git(repo, &["config", "user.email", "ana@example.com"]);
            fs::write(run.path(repo).join("old.txt"), "one\ntwo\nthree\n").unwrap();
            run.git(repo, &["add", "-A"]);
            run.git(repo, &["commit", "-qm", "first"]);
            run.git(repo, &["remote", "add", "origin", run.path(&bare).to_str().unwrap()]);
            run.git(repo, &["push", "-q", "origin", "main"]);
            let hook = HOOK.replace("TARGET", target).replace("NAME", repo);
            run.script(&format!("{repo}/.git/hooks/reference-transaction"), &hook);
            run.script(
                &format!("{bare}/hooks/post-receive"),
                &format!("echo {repo} >> HOME/pushed; crash push"),
            );
        }
        run.ok(&["project", "new", "tienda", run.path("api").to_str().unwrap()]);
        run.ok(&["project", "add", "tienda", run.path("web").to_str().unwrap()]);
        run
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().canonicalize().unwrap().join(name)
    }

    fn script(&self, name: &str, text: &str) {
        let text = format!("#!/bin/sh\n{CRASH}{text}");
        let text = text.replace("HOME/", &format!("{}/", self.path("").display()).replace("//", "/"));
        // Not the `bcode` of whoever runs the tests.
        let text = text.replace("BC core", &format!("{} core", env!("CARGO_BIN_EXE_bcode")));
        fs::write(self.path(name), text).unwrap();
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn git(&self, repo: &str, args: &[&str]) -> String {
        let mut git = Command::new("git");
        git.current_dir(self.path(repo)).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
        let output = git.output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        stdout(&output).trim().to_owned()
    }

    /// It starts the core if there is none, so all have the same environment.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = bc(self.home.path(), args);
        let path = format!("{}:{}", self.path("bin").display(), std::env::var("PATH").unwrap());
        command.env("PATH", path).env("SHELL", self.path("bin/shell"));
        command.env("BC_CLAUDE", self.path("bin/claude")).env("CLAUDE_CONFIG_DIR", self.path("claude"));
        command.env("GIT_CONFIG_GLOBAL", "/dev/null").current_dir(self.path("api"));
        command
    }

    /// The core may be killed meanwhile.
    fn bc(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let output = self.bc(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        stdout(&output).to_owned()
    }

    /// Answers what is asked until the plan ends.
    fn until_done(&self) -> Value {
        let end = Instant::now() + LIMIT;
        loop {
            let output = self.bc(&["plan", "status", "orders", "--json"]);
            if let Ok(plan) = serde_json::from_slice::<Value>(&output.stdout) {
                if plan["status"] == "done" {
                    return plan;
                }
                let failed = plan["finish"].as_array().unwrap().iter().any(|step| step["state"] == "failed");
                if failed || Instant::now() > end {
                    let log = fs::read_to_string(self.path("core.log")).unwrap_or_default();
                    let errors = self.lines("errors");
                    panic!("{}\n{log}\n{errors:?}", self.ok(&["plan", "status", "orders"]));
                }
            }
            self.bc(&["plan", "answer", "orders", "end", "both"]);
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The lines of a file that a script writes.
    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.path(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    fn crashes(&self) -> BTreeSet<String> {
        let names = fs::read_dir(self.path("crashed")).unwrap();
        names.map(|dir| dir.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[track_caller]
    fn no_traces(&self) {
        for repo in ["api", "web"] {
            let mut all = self.git(repo, &["branch", "-a"]);
            all += &self.git(repo, &["log", "--all", "--format=%B%an%ae%cn%ce"]);
            all += &self.git(&format!("{repo}.git"), &["log", "--all", "--format=%B%an%ae%cn%ce%D"]);
            let all = all.to_lowercase();
            for text in ["better", "claude", "wip/", "orders"] {
                assert!(!all.contains(text), "{text:?} in {all}");
            }
            assert_eq!(self.git(repo, &["worktree", "list"]).lines().count(), 1);
            assert_eq!(self.git(repo, &["status", "--porcelain"]), "");
        }
        assert!(!self.path("worktrees/orders").exists());
    }

    fn file(&self, repo: &str, of: &str) -> String {
        self.git(repo, &["show", of])
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.command(&["core", "stop", "--force"]).stderr(Stdio::null()).status();
    }
}

fn plan_file(run: &Run, finish: &str) -> PathBuf {
    let path = run.path("plan.yml");
    fs::write(&path, format!("{PLAN}finish: {finish}\n")).unwrap();
    path
}

fn submit(run: &Run, plan: &Path) {
    run.ok(&["plan", "new", "orders", "--file", plan.to_str().unwrap()]);
    run.ok(&["plan", "submit", "orders", "--start"]);
}

#[test]
fn ends_in_both_repositories_although_the_core_dies_in_every_state() {
    let run = Run::new("main");
    submit(&run, &plan_file(&run, "[commit, merge, tests, clean]"));
    run.until_done();
    let status = run.ok(&["plan", "status", "orders"]);
    assert!(
        status.contains("api on main: integrated") && status.contains("web on main: integrated"),
        "{status}"
    );
    let all =
        ["prepare", "work", "commit", "conflict", "merge", "tests", "integrate", "clean"].map(str::to_owned);
    assert_eq!(run.crashes(), BTreeSet::from(all));
    assert_eq!(run.lines("moved"), ["api", "web"], "each one moved once");
    assert_eq!(run.file("api", "main:old.txt"), "one\nendpoint\nfilter\nthree");
    assert_eq!(run.file("web", "main:page.txt"), "page");
    let log = run.git("api", &["log", "--topo-order", "--format=%s"]);
    assert_eq!(log.lines().filter(|title| title.starts_with("Merge ")).count(), 1, "{log}");
    assert_eq!(log.lines().count(), 5, "{log}");
    run.no_traces();
    run.ok(&["plan", "rm", "orders"]);
    assert_eq!(run.ok(&["plan", "ls"]), "no plans\n");
}

#[test]
fn pushes_and_opens_each_pull_request_once() {
    let run = Run::new("feat/order-history");
    submit(&run, &plan_file(&run, "[commit, merge, push, pr, clean]"));
    let plan = run.until_done();
    let crashes = run.crashes();
    for when in ["prepare", "work", "commit", "conflict", "merge", "integrate", "push", "pr", "clean"] {
        assert!(crashes.contains(when), "it was not killed in {when}");
    }
    assert_eq!(run.lines("moved"), ["api", "web"]);
    assert_eq!(run.lines("pushed"), ["api", "web"]);
    assert_eq!(run.lines("created"), ["api", "web"]);
    assert_eq!(plan["repos"][1]["pr"], "https://example.com/web/1");
    for repo in ["api", "web"] {
        assert_eq!(run.git(repo, &["log", "--format=%s", "main"]), "first");
        let branches = run.git(&format!("{repo}.git"), &["branch", "--format=%(refname:short)"]);
        assert_eq!(branches, "feat/order-history\nmain");
    }
    run.no_traces();
}
