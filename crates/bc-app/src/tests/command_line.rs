//! The `bcode` command in Settings, over temporary folders: the prompt of the
//! administrator is replaced by the same script run without privileges.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use bc_client::command::{Elevate, Elevated, Place};

use super::*;
use crate::command_line::{self, Installer};

/// Runs the script the way the administrator's shell would, without privileges.
struct Local;

impl Elevate for Local {
    fn run(&self, args: &[String]) -> Elevated {
        let out = Command::new("/bin/sh").args(["-c", &unapple(&args[1])]).output().unwrap();
        match out.status.success() {
            true => Elevated::Done,
            false => Elevated::Failed(String::from_utf8_lossy(&out.stderr).into()),
        }
    }
}

/// The prompt that the user cancels.
struct Cancel;

impl Elevate for Cancel {
    fn run(&self, _: &[String]) -> Elevated {
        Elevated::Cancelled
    }
}

/// The script of an AppleScript `do shell script` string, unescaped.
fn unapple(command: &str) -> String {
    let body = command
        .strip_prefix("do shell script \"")
        .and_then(|s| s.strip_suffix("\" with administrator privileges"))
        .expect("the admin command");
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next().expect("an escaped character")),
            c => out.push(c),
        }
    }
    out
}

/// The program inside a better-code.app of the test folder.
fn program(root: &Path) -> PathBuf {
    let bin = root.join("better-code.app/Contents/MacOS");
    fs::create_dir_all(&bin).unwrap();
    let bc = bin.join("bcode");
    fs::write(&bc, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&bc, fs::Permissions::from_mode(0o755)).unwrap();
    bc
}

/// The command in `bin`, with the test's program and runner.
fn setup(root: &Path, elevate: Arc<dyn Elevate>) -> (Installer, PathBuf) {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let place = Place::at(bin.join("bcode"));
    let setup = Installer {
        place,
        elevate,
        program: Ok(program(&root.join("apps"))),
        shell: "/bin/sh".into(),
        path: None,
        fake: None,
    };
    (setup, bin)
}

#[gpui_kit::test]
async fn the_command_is_installed_and_removed_from_settings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, Arc::default()).await;
    let (setup, bin) = setup(dir.path(), Arc::new(Local));
    let link = setup.place.link.clone();
    let program = setup.program.clone().unwrap();
    ui.cx.update(|cx| command_line::install(setup, cx));
    ui.settle();
    ui.show_settings(Page::General);
    assert!(ui.sees("command-install"));
    assert!(!ui.sees("command-uninstall"));

    ui.click("command-install");
    assert_eq!(fs::read_link(&link).unwrap(), program);
    assert!(ui.sees("command-uninstall"));
    assert!(!ui.sees("command-install"));

    ui.click("command-uninstall");
    assert!(fs::symlink_metadata(&link).is_err());
    assert!(ui.sees("command-install"));
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
}

#[gpui_kit::test]
async fn somebody_elses_bc_is_asked_about_and_comes_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, Arc::default()).await;
    let (setup, bin) = setup(dir.path(), Arc::new(Local));
    let (link, backup) = (setup.place.link.clone(), setup.place.backup.clone());
    let other = dir.path().join("npm-bcode");
    fs::write(&other, "npm").unwrap();
    symlink(&other, &link).unwrap();
    ui.cx.update(|cx| command_line::install(setup, cx));
    ui.settle();
    ui.show_settings(Page::General);

    // Cancelled in the dialog: nothing changes.
    ui.click("command-install");
    assert!(ui.act(|window, cx| window.has_active_dialog(cx)));
    ui.press("escape");
    assert_eq!(fs::read_link(&link).unwrap(), other);
    assert!(fs::symlink_metadata(&backup).is_err());

    // Confirmed: the other one is kept, and it is back on uninstall.
    ui.click("command-install");
    ui.click("ok");
    assert!(fs::symlink_metadata(&backup).is_ok());
    assert_ne!(fs::read_link(&link).unwrap(), other);
    ui.click("command-uninstall");
    assert_eq!(fs::read_link(&link).unwrap(), other);
    assert!(fs::symlink_metadata(&backup).is_err());
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 1);
}

#[gpui_kit::test]
async fn a_cancelled_administrator_prompt_changes_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, Arc::default()).await;
    let (setup, bin) = setup(dir.path(), Arc::new(Cancel));
    let link = setup.place.link.clone();
    // Not writable: the change needs the administrator.
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();
    ui.cx.update(|cx| command_line::install(setup, cx));
    ui.settle();
    ui.show_settings(Page::General);
    ui.click("command-install");
    ui.settle();
    assert!(fs::symlink_metadata(&link).is_err());
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
}

#[gpui_kit::test]
async fn without_the_app_there_is_no_command_to_install(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, Arc::default()).await;
    let (mut setup, _) = setup(dir.path(), Arc::new(Local));
    setup.program = Err("the program of better-code is missing: install better-code again".into());
    ui.cx.update(|cx| command_line::install(setup, cx));
    ui.settle();
    ui.show_settings(Page::General);
    // Neither button: there is no app to link to.
    assert!(!ui.sees("command-install"));
    assert!(!ui.sees("command-uninstall"));
}
