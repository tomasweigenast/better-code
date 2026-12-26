//! A shell beside a session opens where the session works: in the worktree
//! that a Claude session moved into, or in its folder.

use std::fs;
use std::path::Path;
use std::process::Command;

use bc_proto::*;
use serde_json::json;

use crate::harness::{Client, Core};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "Ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

/// A repository with a commit, and a `src` folder.
fn repo(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.txt"), "lib\n").unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "first"]);
}

/// The project of the core: `api` and `web`, both repositories.
fn project(core: &Core) -> (Project, Client) {
    for name in ["api", "web"] {
        repo(&core.path(name));
    }
    (core.project(), core.connect())
}

fn worktree(core: &Core, repo: &str, name: &str) -> std::path::PathBuf {
    let path = core.path(name);
    git(&core.path(repo), &["worktree", "add", "-q", "-b", name, path.to_str().unwrap()]);
    path
}

fn beside(c: &mut Client, folder: FolderId, session: &str) -> Session {
    c.session(Request::StartSession(StartSession {
        place: Place::Folder(folder),
        kind: SessionKind::Shell,
        name: None,
        args: vec!["cat".into()],
        size: Size::default(),
        beside: Some(session.into()),
    }))
}

fn moved(c: &mut Client, session: &str, cwd: &Path) {
    c.hook(session, "UserPromptSubmit", json!({"cwd": cwd.display().to_string()}));
}

#[test]
fn a_shell_beside_a_claude_session_in_a_worktree_opens_there() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let claude = c.start(Place::Folder(project.folders[0].id), SessionKind::Claude, &[]);
    let wt = worktree(&core, "api", "feat-wt");
    moved(&mut c, &claude.id, &wt);
    let shell = beside(&mut c, project.folders[0].id, &claude.id);
    assert_eq!(shell.cwd, wt);
    assert_eq!(shell.folder, project.folders[0].id);
    assert_eq!(shell.plan, None);
}

#[test]
fn the_subfolder_of_a_monorepo_is_kept_in_the_worktree() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let claude = c.start(Place::Directory(core.path("api/src")), SessionKind::Claude, &[]);
    assert_eq!(claude.cwd, core.path("api/src"));
    let wt = worktree(&core, "api", "feat-src");
    moved(&mut c, &claude.id, &wt.join("src"));
    let shell = beside(&mut c, project.folders[0].id, &claude.id);
    assert_eq!(shell.cwd, wt.join("src"));
}

#[test]
fn a_plain_cd_and_an_unrelated_repository_change_nothing() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let claude = c.start(Place::Folder(project.folders[0].id), SessionKind::Claude, &[]);
    moved(&mut c, &claude.id, &core.path("api/src"));
    assert_eq!(beside(&mut c, project.folders[0].id, &claude.id).cwd, core.path("api"));
    let other = core.path("other");
    repo(&other);
    moved(&mut c, &claude.id, &other);
    assert_eq!(beside(&mut c, project.folders[0].id, &claude.id).cwd, core.path("api"));
}

#[test]
fn a_deleted_worktree_falls_back_to_the_folder() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let claude = c.start(Place::Folder(project.folders[0].id), SessionKind::Claude, &[]);
    let wt = worktree(&core, "api", "feat-gone");
    moved(&mut c, &claude.id, &wt);
    fs::remove_dir_all(&wt).unwrap();
    assert_eq!(beside(&mut c, project.folders[0].id, &claude.id).cwd, core.path("api"));
}

#[test]
fn a_shell_beside_a_shell_opens_in_that_directory() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let first = c.start(Place::Directory(core.path("web/src")), SessionKind::Shell, &["cat"]);
    assert_eq!(first.cwd, core.path("web/src"));
    let second = beside(&mut c, project.folders[1].id, &first.id);
    assert_eq!(second.cwd, core.path("web/src"));
}

#[test]
fn a_shell_beside_an_unknown_session_is_as_without_it() {
    let core = Core::new();
    let (project, mut c) = project(&core);
    let shell = beside(&mut c, project.folders[1].id, "nope");
    assert_eq!(shell.cwd, core.path("web"));
}
