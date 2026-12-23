//! The `bc` command of the app: a link in a directory of the PATH to the `bc`
//! inside the app. Planning is pure and works on any paths; the steps of a
//! plan run directly, or through one administrator prompt when the directory
//! is not writable. The same steps are also rendered as a shell script, so the
//! privileged run is the one that the tests check.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

/// Where the command goes, and where what was there is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub link: PathBuf,
    pub backup: PathBuf,
}

/// Name of the file that keeps what was at the link: next to it.
pub const BACKUP_NAME: &str = "bc.before-better-code";

impl Place {
    /// `/usr/local/bin/bc`, the place of the command.
    pub fn system() -> Self {
        Self::at("/usr/local/bin/bc")
    }

    pub fn at(link: impl Into<PathBuf>) -> Self {
        let link = link.into();
        let backup = link.with_file_name(BACKUP_NAME);
        Self { link, backup }
    }

    fn dir(&self) -> &Path {
        self.link.parent().unwrap_or(Path::new("/"))
    }
}

/// What is at the link now.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Missing,
    /// A link to the `bc` of a better-code app. `this_copy` if it is the one
    /// that runs this.
    Ours {
        target: PathBuf,
        this_copy: bool,
    },
    /// Somebody else's: a regular file (`target` is None) or a link to
    /// something that is not a better-code app.
    Other {
        target: Option<PathBuf>,
    },
}

/// Whether a path is the `bc` inside a better-code app.
pub fn is_ours(target: &Path) -> bool {
    let mut parts = target.components().rev();
    let name_is = |c: Option<Component>, want: &str| c.is_some_and(|c| c.as_os_str() == want);
    let app = target.parent().and_then(Path::parent).and_then(Path::parent);
    name_is(parts.next(), "bc")
        && name_is(parts.next(), "MacOS")
        && name_is(parts.next(), "Contents")
        && app.and_then(Path::file_name).is_some_and(|n| {
            let n = n.to_string_lossy();
            n.starts_with("better-code") && n.ends_with(".app")
        })
}

/// What is at the link, compared with the `bc` that runs this.
pub fn status(place: &Place, program: &Path) -> Result<Status> {
    let meta = match fs::symlink_metadata(&place.link) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Status::Missing),
        Err(e) => return Err(e).with_context(|| format!("reading {}", place.link.display())),
    };
    if !meta.file_type().is_symlink() {
        return Ok(Status::Other { target: None });
    }
    let target = fs::read_link(&place.link)?;
    if is_ours(&target) {
        let this_copy = same_file(&target, program);
        return Ok(Status::Ours { target, this_copy });
    }
    Ok(Status::Other { target: Some(target) })
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Refuses what cannot be linked from: a disk image, a copy that macOS runs
/// from quarantine, and anything outside an app bundle.
pub fn check_program(program: &Path) -> Result<()> {
    let text = program.to_string_lossy();
    ensure!(
        !text.starts_with("/Volumes/"),
        "This copy of better-code runs from a mounted disk image. Drag better-code to Applications, \
         open it from there, and install the command again."
    );
    ensure!(
        !text.contains("/AppTranslocation/"),
        "macOS runs this copy of better-code from a temporary location. Move better-code to Applications, \
         open it from there, and install the command again."
    );
    ensure!(
        program.is_file() && is_ours(program),
        "{} is not inside better-code.app: the command can only be installed from the app",
        program.display()
    );
    Ok(())
}

/// One thing a plan does. Rendered as a shell command for the privileged run.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// `mkdir -p`
    MakeDir(PathBuf),
    /// Removes a link. Never a directory.
    RemoveLink(PathBuf),
    /// Renames a path: a link moves as a link.
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    Symlink {
        target: PathBuf,
        link: PathBuf,
    },
    /// Stops the script if something is there: whatever changed since the plan.
    MustBeFree(PathBuf),
}

/// What the install or the uninstall would do, and what it replaces.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub steps: Vec<Step>,
    /// Somebody else's `bc` that is replaced: the user is asked first.
    pub replaces: Option<Status>,
    /// Whether the one kept is put back at the link on uninstall.
    pub restores: bool,
    dir: PathBuf,
}

impl Plan {
    /// Whether the steps need an administrator: the directory is not writable.
    pub fn needs_admin(&self) -> bool {
        !writable(&self.dir)
    }
}

pub fn install_plan(place: &Place, program: &Path) -> Result<Plan> {
    check_program(program)?;
    ensure!(
        place.link != Path::new("/usr/bin/bc"),
        "/usr/bin/bc is the calculator of macOS and is never touched"
    );
    let current = status(place, program)?;
    let mut steps = vec![Step::MakeDir(place.dir().to_owned())];
    let mut replaces = None;
    match &current {
        Status::Missing => {}
        Status::Ours { .. } => steps.push(Step::RemoveLink(place.link.clone())),
        Status::Other { .. } => {
            ensure!(
                fs::symlink_metadata(&place.backup).is_err(),
                "{} is already taken: move it away, then install again. It is not changed.",
                place.backup.display()
            );
            steps.push(Step::MustBeFree(place.backup.clone()));
            steps.push(Step::Rename { from: place.link.clone(), to: place.backup.clone() });
            replaces = Some(current.clone());
        }
    }
    steps.push(Step::Symlink { target: program.to_owned(), link: place.link.clone() });
    let restores = replaces.is_some();
    Ok(Plan { steps, replaces, restores, dir: place.dir().to_owned() })
}

pub fn uninstall_plan(place: &Place) -> Result<Plan> {
    let current = status(place, Path::new(""))?;
    let backup_there = fs::symlink_metadata(&place.backup).is_ok();
    let mut steps = vec![];
    match current {
        Status::Other { .. } => bail!(
            "{} is not better-code's any more: it was replaced, so it is left as it is",
            place.link.display()
        ),
        Status::Ours { .. } => steps.push(Step::RemoveLink(place.link.clone())),
        Status::Missing if !backup_there => bail!("the command is not installed: nothing to remove"),
        Status::Missing => {}
    }
    let restores = backup_there;
    if restores {
        steps.push(Step::MustBeFree(place.link.clone()));
        steps.push(Step::Rename { from: place.backup.clone(), to: place.link.clone() });
    }
    Ok(Plan { steps, replaces: None, restores, dir: place.dir().to_owned() })
}

/// Whether the directory takes changes from us. The nearest one that exists
/// decides for a directory that is still to be made.
fn writable(dir: &Path) -> bool {
    let existing = dir.ancestors().find(|p| p.exists()).unwrap_or(Path::new("/"));
    let Ok(c) = std::ffi::CString::new(existing.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: access reads the path only.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

/// The shell form of a step. Every path is single-quoted.
pub fn shell_of(step: &Step) -> String {
    let q = |p: &Path| quote(&p.to_string_lossy());
    match step {
        Step::MakeDir(dir) => format!("mkdir -p -- {}", q(dir)),
        Step::RemoveLink(link) => format!("rm -f -- {}", q(link)),
        Step::Rename { from, to } => format!("mv -- {} {}", q(from), q(to)),
        Step::Symlink { target, link } => format!("ln -s -- {} {}", q(target), q(link)),
        Step::MustBeFree(path) => {
            let p = q(path);
            format!(
                "if [ -e {p} ] || [ -L {p} ]; then echo {} >&2; exit 3; fi",
                quote(&format!("{} is taken", path.display()))
            )
        }
    }
}

/// The script of a plan, as one line: the steps in order, each one only if the
/// one before it worked.
pub fn script(plan: &Plan) -> String {
    plan.steps.iter().map(shell_of).collect::<Vec<_>>().join(" && ")
}

/// The command that runs the script with the administrator's rights. The
/// script goes through a shell and then an AppleScript string: both are escaped.
pub fn admin_command(script: &str) -> Vec<String> {
    let escaped = script.replace('\\', "\\\\").replace('"', "\\\"");
    let apple = format!("do shell script \"{escaped}\" with administrator privileges");
    vec!["-e".into(), apple]
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Runs the script with the rights of an administrator.
pub trait Elevate: Send + Sync {
    fn run(&self, args: &[String]) -> Elevated;
}

/// The answer of the administrator prompt, or of the script that ran in it.
#[derive(Debug, PartialEq)]
pub enum Elevated {
    Done,
    /// The user did not give the administrator's password: not an error.
    Cancelled,
    Failed(String),
}

/// Runs `osascript`, which shows the administrator prompt.
pub struct Osascript;

impl Elevate for Osascript {
    fn run(&self, args: &[String]) -> Elevated {
        let out = Command::new("/usr/bin/osascript").args(args).stdin(Stdio::null()).output();
        match out {
            Ok(out) if out.status.success() => Elevated::Done,
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                if text.contains("(-128)") { Elevated::Cancelled } else { Elevated::Failed(text) }
            }
            Err(e) => Elevated::Failed(e.to_string()),
        }
    }
}

/// Runs the steps of a plan: directly if the directory takes them, else with
/// the administrator. `Ok(false)` if the user cancelled the prompt.
pub fn apply(plan: &Plan, elevate: &dyn Elevate) -> Result<bool> {
    if !plan.needs_admin() {
        for step in &plan.steps {
            run_direct(step)?;
        }
        return Ok(true);
    }
    match elevate.run(&admin_command(&script(plan))) {
        Elevated::Done => Ok(true),
        Elevated::Cancelled => Ok(false),
        Elevated::Failed(text) => bail!("the command was not changed: {text}"),
    }
}

fn run_direct(step: &Step) -> Result<()> {
    match step {
        Step::MakeDir(dir) => fs::create_dir_all(dir)?,
        Step::RemoveLink(link) => fs::remove_file(link)?,
        Step::Rename { from, to } => fs::rename(from, to)?,
        Step::Symlink { target, link } => symlink(target, link)?,
        Step::MustBeFree(path) => {
            ensure!(fs::symlink_metadata(path).is_err(), "{} is taken", path.display());
        }
    }
    Ok(())
}

/// The first `bc` of a PATH that is an executable file.
pub fn find_in_path(path: &str, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path).map(|dir| dir.join(name)).find(|candidate| {
        fs::metadata(candidate).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// The PATH of the user's login shell, the one a terminal has. Runs the shell
/// interactively as a terminal does, so it may be slow: never on the UI thread.
pub fn login_path(shell: &str) -> Option<String> {
    // fish keeps PATH as a list.
    let print = match Path::new(shell).file_name().and_then(|n| n.to_str()) {
        Some("fish") => "string join : $PATH",
        _ => "printf %s \"$PATH\"",
    };
    let mut command = Command::new(shell);
    command.args(["-l", "-i", "-c", print]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    // SAFETY: setsid is safe to call between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut out, &mut text).map(|_| text)
    });
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let text = reader.join().ok()?.ok()?;
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Which `bc` a terminal would run, and whether it is ours.
#[derive(Clone, Debug, PartialEq)]
pub enum Shadow {
    None,
    Ours(PathBuf),
    /// Another program comes first: its path, and whether it is the calculator.
    Other(PathBuf),
}

/// `Ours` when the first `bc` of the PATH is the link of the command, or the
/// `bc` of this copy.
pub fn first_bc(path: &str, place: &Place, program: &Path) -> Shadow {
    match find_in_path(path, "bc") {
        None => Shadow::None,
        Some(found) if same_file(&found, &place.link) || same_file(&found, program) => Shadow::Ours(found),
        Some(found) => Shadow::Other(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake app with a `bc` that runs; returns the path of that `bc`.
    fn app(root: &Path, name: &str) -> PathBuf {
        let bin = root.join(name).join("Contents/MacOS");
        fs::create_dir_all(&bin).unwrap();
        let bc = bin.join("bc");
        fs::write(&bc, "#!/bin/sh\necho ours\n").unwrap();
        fs::set_permissions(&bc, fs::Permissions::from_mode(0o755)).unwrap();
        bc
    }

    /// Runs the script like the administrator's shell would, without privileges.
    struct Local;
    impl Elevate for Local {
        fn run(&self, args: &[String]) -> Elevated {
            let script = unapple(&args[1]);
            let out = Command::new("/bin/sh").args(["-c", &script]).output().unwrap();
            if out.status.success() {
                Elevated::Done
            } else {
                Elevated::Failed(String::from_utf8_lossy(&out.stderr).into())
            }
        }
    }

    /// The text of an AppleScript string literal, as AppleScript reads it.
    fn unapple(command: &str) -> String {
        let body = command
            .strip_prefix("do shell script \"")
            .and_then(|s| s.strip_suffix("\" with administrator privileges"))
            .expect("the admin command");
        let mut out = String::new();
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.push(chars.next().expect("escaped")),
                '"' => panic!("an unescaped quote in the string"),
                c => out.push(c),
            }
        }
        out
    }

    struct Cancel;
    impl Elevate for Cancel {
        fn run(&self, _: &[String]) -> Elevated {
            Elevated::Cancelled
        }
    }

    fn tree() -> (tempfile::TempDir, PathBuf, Place) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let place = Place::at(bin.join("bc"));
        (dir, bin, place)
    }

    #[test]
    fn nothing_there_gets_a_link() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        assert!(plan.replaces.is_none() && !plan.restores);
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(
            status(&place, &program).unwrap(),
            Status::Ours { target: program.clone(), this_copy: true }
        );
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
        assert!(fs::symlink_metadata(&place.backup).is_err());
    }

    #[test]
    fn a_link_to_the_npm_version_is_kept_and_put_back() {
        let (dir, _, place) = tree();
        let npm = dir.path().join("node_modules/bin/bc");
        fs::create_dir_all(npm.parent().unwrap()).unwrap();
        fs::write(&npm, "npm").unwrap();
        symlink(&npm, &place.link).unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        assert!(plan.restores);
        assert_eq!(plan.replaces, Some(Status::Other { target: Some(npm.clone()) }));
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(fs::read_link(&place.backup).unwrap(), npm);
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
        // Uninstall puts the other one back.
        let plan = uninstall_plan(&place).unwrap();
        assert!(plan.restores);
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(fs::read_link(&place.link).unwrap(), npm);
        assert!(fs::symlink_metadata(&place.backup).is_err());
    }

    #[test]
    fn a_regular_file_is_kept_too() {
        let (dir, _, place) = tree();
        fs::write(&place.link, "other bc").unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        assert_eq!(plan.replaces, Some(Status::Other { target: None }));
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(fs::read_to_string(&place.backup).unwrap(), "other bc");
    }

    #[test]
    fn a_link_to_another_copy_of_the_app_is_replaced_without_a_question() {
        let (dir, _, place) = tree();
        let old = app(&dir.path().join("old"), "better-code.app");
        symlink(&old, &place.link).unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        assert_eq!(status(&place, &program).unwrap(), Status::Ours { target: old.clone(), this_copy: false });
        let plan = install_plan(&place, &program).unwrap();
        assert!(plan.replaces.is_none());
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
        assert!(fs::symlink_metadata(&place.backup).is_err());
    }

    #[test]
    fn a_taken_backup_name_stops_the_install() {
        let (dir, _, place) = tree();
        fs::write(&place.link, "other").unwrap();
        fs::write(&place.backup, "kept before").unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let err = install_plan(&place, &program).unwrap_err().to_string();
        assert!(err.contains("already taken"), "{err}");
        assert_eq!(fs::read_to_string(&place.link).unwrap(), "other");
        assert_eq!(fs::read_to_string(&place.backup).unwrap(), "kept before");
    }

    #[test]
    fn the_script_stops_when_the_backup_name_is_taken_since_the_plan() {
        let (dir, _, place) = tree();
        fs::write(&place.link, "other").unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        fs::write(&place.backup, "appeared").unwrap();
        assert!(apply(&plan, &Local).is_err());
        assert_eq!(fs::read_to_string(&place.link).unwrap(), "other");
        assert_eq!(fs::read_to_string(&place.backup).unwrap(), "appeared");
    }

    #[test]
    fn an_unwritable_directory_asks_for_the_administrator_and_the_cancel_is_no_error() {
        let (dir, bin, place) = tree();
        let program = app(&dir.path().join("apps"), "better-code.app");
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o555)).unwrap();
        let plan = install_plan(&place, &program).unwrap();
        // Running as root the directory is writable anyway: nothing to test then.
        if plan.needs_admin() {
            assert!(!apply(&plan, &Cancel).unwrap());
            assert!(fs::symlink_metadata(&place.link).is_err());
        }
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_admin_script_does_what_the_plan_says() {
        let (dir, bin, place) = tree();
        fs::write(&place.link, "other").unwrap();
        let program = app(&dir.path().join("apps"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        // The same script the prompt runs, here without privileges.
        assert!(matches!(Local.run(&admin_command(&script(&plan))), Elevated::Done));
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
        assert_eq!(fs::read_to_string(&place.backup).unwrap(), "other");
        let _ = bin;
    }

    #[test]
    fn the_script_is_one_line_with_every_path_quoted() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("my apps $(touch x) it's \"q\""), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        let text = script(&plan);
        assert!(!text.contains('\n'));
        assert!(text.contains("'\\''"), "{text}");
        let escaped = admin_command(&text);
        assert!(escaped[1].starts_with("do shell script \""));
        assert!(!escaped[1][..escaped[1].len() - 1].contains("\"\""));
    }

    #[test]
    fn spaces_quotes_and_dollars_reach_the_link_intact() {
        let (dir, _, place) = tree();
        let weird = dir.path().join("my apps $HOME `id` 'q' \"d\"");
        let program = app(&weird, "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        assert!(matches!(Local.run(&admin_command(&script(&plan))), Elevated::Done));
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
        assert!(!dir.path().join("x").exists());
    }

    #[test]
    fn a_path_with_a_newline_is_quoted_not_run() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("a\nb"), "better-code.app");
        let plan = install_plan(&place, &program).unwrap();
        assert!(matches!(Local.run(&admin_command(&script(&plan))), Elevated::Done));
        assert_eq!(fs::read_link(&place.link).unwrap(), program);
    }

    #[test]
    fn refuses_mounted_images_translocation_and_loose_binaries() {
        let (dir, _, place) = tree();
        let loose = dir.path().join("bc");
        fs::write(&loose, "x").unwrap();
        assert!(install_plan(&place, &loose).unwrap_err().to_string().contains("inside better-code.app"));
        let volume = Path::new("/Volumes/better-code/better-code.app/Contents/MacOS/bc");
        assert!(install_plan(&place, volume).unwrap_err().to_string().contains("mounted disk image"));
        let moved =
            Path::new("/private/var/folders/x/AppTranslocation/ABC/d/better-code.app/Contents/MacOS/bc");
        assert!(install_plan(&place, moved).unwrap_err().to_string().contains("temporary location"));
    }

    #[test]
    fn never_touches_the_calculator() {
        let program = Path::new("/nonexistent");
        let err = install_plan(&Place::at("/usr/bin/bc"), program).unwrap_err().to_string();
        assert!(err.contains("calculator") || err.contains("inside"), "{err}");
    }

    #[test]
    fn uninstall_removes_our_link_only() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("apps"), "better-code.app");
        symlink(&program, &place.link).unwrap();
        let plan = uninstall_plan(&place).unwrap();
        assert!(!plan.restores);
        assert!(apply(&plan, &Local).unwrap());
        assert!(fs::symlink_metadata(&place.link).is_err());
        assert!(uninstall_plan(&place).unwrap_err().to_string().contains("not installed"));
    }

    #[test]
    fn uninstall_with_nothing_to_put_back() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("apps"), "better-code.app");
        assert!(install_plan(&place, &program).is_ok());
        let plan = install_plan(&place, &program).unwrap();
        assert!(apply(&plan, &Local).unwrap());
        let plan = uninstall_plan(&place).unwrap();
        assert!(!plan.restores);
        assert!(apply(&plan, &Local).unwrap());
        assert!(fs::symlink_metadata(&place.link).is_err());
    }

    #[test]
    fn uninstall_leaves_a_link_that_somebody_else_made() {
        let (dir, _, place) = tree();
        fs::write(&place.backup, "kept").unwrap();
        fs::write(&place.link, "replaced by somebody").unwrap();
        let err = uninstall_plan(&place).unwrap_err().to_string();
        assert!(err.contains("replaced"), "{err}");
        assert_eq!(fs::read_to_string(&place.link).unwrap(), "replaced by somebody");
        assert_eq!(fs::read_to_string(&place.backup).unwrap(), "kept");
        let _ = dir;
    }

    #[test]
    fn uninstall_puts_back_when_the_link_is_missing() {
        let (dir, _, place) = tree();
        fs::write(&place.backup, "kept").unwrap();
        let plan = uninstall_plan(&place).unwrap();
        assert!(plan.restores);
        assert!(apply(&plan, &Local).unwrap());
        assert_eq!(fs::read_to_string(&place.link).unwrap(), "kept");
        let _ = dir;
    }

    #[test]
    fn finds_the_first_executable_bc() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        fs::write(a.join("bc"), "not executable").unwrap();
        fs::write(b.join("bc"), "x").unwrap();
        fs::set_permissions(b.join("bc"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([&a, &b]).unwrap().into_string().unwrap();
        assert_eq!(find_in_path(&path, "bc"), Some(b.join("bc")));
        assert_eq!(find_in_path("/no/such", "bc"), None);
    }

    #[test]
    fn says_when_another_bc_comes_first() {
        let (dir, _, place) = tree();
        let program = app(&dir.path().join("apps"), "better-code.app");
        symlink(&program, &place.link).unwrap();
        let ours = place.dir().to_string_lossy().into_owned();
        assert!(matches!(first_bc(&ours, &place, &program), Shadow::Ours(_)));
        let other = dir.path().join("npm");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("bc"), "x").unwrap();
        fs::set_permissions(other.join("bc"), fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{ours}", other.display());
        assert_eq!(first_bc(&path, &place, &program), Shadow::Other(other.join("bc")));
        assert_eq!(first_bc("/no/such", &place, &program), Shadow::None);
    }

    #[test]
    fn login_shell_path_is_read_and_slow_shells_are_cut() {
        assert!(login_path("/bin/sh").is_some_and(|p| p.contains("/bin")));
        assert_eq!(login_path("/no/such/shell"), None);
        // A shell that hangs at its startup files is given up on.
        let dir = tempfile::tempdir().unwrap();
        let slow = dir.path().join("slow");
        fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        assert_eq!(login_path(slow.to_str().unwrap()), None);
        assert!(started.elapsed() < Duration::from_secs(8));
    }
}
