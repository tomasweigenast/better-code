//! "Open in editor": a folder opens in the editor that the setting names, or in
//! the one that Automatic finds.
//!
//! The app runs it, not the core: the editor must open on the screen the user
//! looks at, and the app only offers folders that it shows (see [`menus`]).
//! Nothing runs through a shell: the words of the setting are the arguments,
//! and the folder is the last one, so a path with spaces or signs is safe.

pub mod menus;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, Result, bail};
use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};

/// An editor that Automatic knows, in the order it is chosen: the first one
/// installed is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Known {
    pub name: &'static str,
    /// The command line tool, as it is typed in a terminal.
    pub command: &'static str,
    /// The application, in /Applications or in ~/Applications.
    pub app: &'static str,
    /// Its bundle identifier, for `open -b` when there is no command to run.
    pub bundle: &'static str,
    /// The command line tool inside the application, for when it is not in PATH.
    pub bundled: &'static str,
}

pub const KNOWN: [Known; 4] = [
    Known {
        name: "Visual Studio Code",
        command: "code",
        app: "Visual Studio Code.app",
        bundle: "com.microsoft.VSCode",
        bundled: "Contents/Resources/app/bin/code",
    },
    Known {
        name: "Cursor",
        command: "cursor",
        app: "Cursor.app",
        bundle: "com.todesktop.230313mzl4w4u92",
        bundled: "Contents/Resources/app/bin/cursor",
    },
    Known {
        name: "Zed",
        command: "zed",
        app: "Zed.app",
        bundle: "dev.zed.Zed",
        bundled: "Contents/MacOS/cli",
    },
    Known {
        name: "Sublime Text",
        command: "subl",
        app: "Sublime Text.app",
        bundle: "com.sublimetext.4",
        bundled: "Contents/SharedSupport/bin/subl",
    },
];

/// Where programs and applications are found. The real one looks on the disk;
/// the tests say what is installed.
pub trait Probe {
    /// The file that runs `program`. A path with a slash is itself; a name is
    /// looked up in PATH and in the folders that an app started from Finder
    /// does not have in its PATH.
    fn lookup(&self, program: &Path) -> Option<PathBuf>;
    /// The bundle of an application, if it is installed.
    fn app(&self, app: &str) -> Option<PathBuf>;
}

/// Folders that a terminal has in PATH, but an app started from Finder may not.
const EXTRA_DIRS: [&str; 4] = ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin"];

pub struct System;

impl Probe for System {
    fn lookup(&self, program: &Path) -> Option<PathBuf> {
        if program.components().count() > 1 {
            return executable(program).then(|| program.to_path_buf());
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let home = std::env::home_dir().map(|home| home.join(".local/bin"));
        std::env::split_paths(&path)
            .chain(EXTRA_DIRS.iter().map(PathBuf::from))
            .chain(home)
            .map(|dir| dir.join(program))
            .find(|file| executable(file))
    }

    fn app(&self, app: &str) -> Option<PathBuf> {
        let user = std::env::home_dir().map(|home| home.join("Applications"));
        std::iter::once(PathBuf::from("/Applications"))
            .chain(user)
            .map(|dir| dir.join(app))
            .find(|path| path.is_dir())
    }
}

#[cfg(unix)]
fn executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    file.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(file: &Path) -> bool {
    file.is_file()
}

/// How the folder is opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// The program, with its arguments; the folder comes after them.
    Program { name: String, program: PathBuf, args: Vec<String> },
    /// The application, by its bundle identifier, through `open -b`.
    Bundle { name: String, bundle: String },
    /// The system's handler for folders: on macOS, Finder shows the folder.
    System,
}

impl Launch {
    /// The program and the arguments that open `dir`.
    pub fn command(&self, dir: &Path) -> (PathBuf, Vec<std::ffi::OsString>) {
        let dir = dir.as_os_str().to_owned();
        match self {
            Self::Program { program, args, .. } => {
                let args = args.iter().map(Into::into).chain([dir]).collect();
                (program.clone(), args)
            }
            Self::Bundle { bundle, .. } => {
                (PathBuf::from("/usr/bin/open"), vec!["-b".into(), bundle.into(), dir])
            }
            Self::System if cfg!(target_os = "macos") => (PathBuf::from("/usr/bin/open"), vec![dir]),
            Self::System => (PathBuf::from("xdg-open"), vec![dir]),
        }
    }

    /// What to call it in a message.
    pub fn name(&self) -> &str {
        match self {
            Self::Program { name, .. } | Self::Bundle { name, .. } => name,
            Self::System => "the system",
        }
    }
}

/// Where the setting is, for the messages that it causes.
const WHERE: &str = "Settings > General > Editor, or `bcode config general set editor`";

/// The launch of a known editor: its command if there is one, else its
/// application. `None` if it is not installed.
pub fn installed(known: &Known, probe: &dyn Probe) -> Option<Launch> {
    let name = known.name.to_owned();
    if let Some(program) = probe.lookup(Path::new(known.command)) {
        return Some(Launch::Program { name, program, args: vec![] });
    }
    let app = probe.app(known.app)?;
    match probe.lookup(&app.join(known.bundled)) {
        Some(program) => Some(Launch::Program { name, program, args: vec![] }),
        None => Some(Launch::Bundle { name, bundle: known.bundle.to_owned() }),
    }
}

/// The known editors that are installed, in the order of Automatic.
pub fn installed_known(probe: &dyn Probe) -> Vec<&'static Known> {
    KNOWN.iter().filter(|known| installed(known, probe).is_some()).collect()
}

/// Automatic: VS Code if it is installed, else another known editor that is,
/// else the system's handler.
pub fn automatic(probe: &dyn Probe) -> Launch {
    KNOWN.iter().find_map(|known| installed(known, probe)).unwrap_or(Launch::System)
}

/// The launch that the setting asks for. Empty, or only spaces, is Automatic.
pub fn choose(setting: &str, probe: &dyn Probe) -> Result<Launch> {
    let text = setting.trim();
    if text.is_empty() {
        return Ok(automatic(probe));
    }
    let words = split(text)
        .map_err(|why| anyhow::anyhow!("The editor \"{text}\" is not right: {why}. Set it in {WHERE}."))?;
    let Some((first, args)) = words.split_first() else { return Ok(automatic(probe)) };
    let missing = || anyhow::anyhow!("`{first}` is not installed or not found. Set the editor in {WHERE}.");
    if let Some(known) = KNOWN.iter().find(|known| known.command == first) {
        let launch = installed(known, probe).ok_or_else(missing)?;
        if args.is_empty() {
            return Ok(launch);
        }
        // The application cannot take arguments: only its command can.
        let Launch::Program { name, program, .. } = launch else { return Err(missing()) };
        return Ok(Launch::Program { name, program, args: args.to_vec() });
    }
    let program = probe.lookup(Path::new(first)).ok_or_else(missing)?;
    Ok(Launch::Program { name: first.clone(), program, args: args.to_vec() })
}

/// Splits a command line into its words the way a shell would, without running
/// anything. Spaces separate; `'…'` is literal; in `"…"` only `\"` and `\\`
/// are escapes; outside quotes a `\` escapes the next character. Nothing else
/// is expanded.
pub fn split(text: &str) -> std::result::Result<Vec<String>, &'static str> {
    let mut words = vec![];
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {
                if let Some(word) = word.take() {
                    words.push(word);
                }
            }
            '\'' => {
                let mut quoted = String::new();
                loop {
                    match chars.next() {
                        None => return Err("a quote is not closed"),
                        Some('\'') => break,
                        Some(next) => quoted.push(next),
                    }
                }
                word.get_or_insert_with(String::new).push_str(&quoted);
            }
            '"' => {
                let mut quoted = String::new();
                loop {
                    match chars.next() {
                        None => return Err("a quote is not closed"),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(next @ ('"' | '\\')) => quoted.push(next),
                            Some(next) => {
                                quoted.push('\\');
                                quoted.push(next);
                            }
                            None => return Err("a quote is not closed"),
                        },
                        Some(next) => quoted.push(next),
                    }
                }
                word.get_or_insert_with(String::new).push_str(&quoted);
            }
            '\\' => {
                let next = chars.next().ok_or("it ends with a backslash")?;
                word.get_or_insert_with(String::new).push(next);
            }
            other => word.get_or_insert_with(String::new).push(other),
        }
    }
    if let Some(word) = word {
        words.push(word);
    }
    Ok(words)
}

/// Opens `dir` with the launch, and waits for the command to end: an editor's
/// command returns once it has the folder. A command that fails is the error.
pub fn run(launch: &Launch, dir: &Path) -> Result<()> {
    let (program, args) = launch.command(dir);
    let output =
        Command::new(&program).args(&args).stdin(Stdio::null()).output().with_context(|| {
            format!("`{}` could not start. Check the editor in {WHERE}.", program.display())
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let why = stderr
        .lines()
        .find(|line| !line.trim().is_empty())
        .map_or_else(|| format!("it ended with {}", output.status), str::to_owned);
    bail!("{} did not open {}: {why}. Check the editor in {WHERE}.", launch.name(), dir.display())
}

/// Opens a folder that the app shows in the editor of the setting. Nothing is
/// shown when it works; a failure is a notice that names the setting.
pub fn open(dir: PathBuf, window: &mut Window, cx: &mut App) {
    let setting = Core::global(cx).read(cx).snapshot.settings.editor.clone();
    let opening = cx.background_spawn(async move {
        if !dir.is_dir() {
            bail!("{} is not there any more", dir.display());
        }
        run(&choose(&setting, &System)?, &dir)
    });
    window
        .spawn(cx, async move |cx| {
            if let Err(e) = opening.await {
                let _ = cx.update(|window, cx| show_error(&e, window, cx));
            }
        })
        .detach();
}

/// Says that there is nothing to open, for the command of the palette.
pub fn nothing_to_open(window: &mut Window, cx: &mut App) {
    let text = "Open a session or a stage first, or use its menu: there is no folder to open here.";
    window.push_notification(Notification::warning(text), cx);
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use super::{Launch, Probe, System, choose, run, split};

    /// What is installed: programs found by name, files by path, applications.
    #[derive(Default)]
    struct Fake {
        programs: HashMap<String, PathBuf>,
        files: HashSet<PathBuf>,
        apps: HashMap<String, PathBuf>,
    }

    impl Fake {
        /// A command in /usr/local/bin, as VS Code's installer makes it.
        fn with_program(mut self, name: &str) -> Self {
            self.programs.insert(name.into(), PathBuf::from("/usr/local/bin").join(name));
            self
        }

        fn with_app(mut self, app: &str) -> Self {
            self.apps.insert(app.into(), PathBuf::from("/Applications").join(app));
            self
        }

        fn with_file(mut self, path: &str) -> Self {
            self.files.insert(path.into());
            self
        }
    }

    impl Probe for Fake {
        fn lookup(&self, program: &Path) -> Option<PathBuf> {
            if program.components().count() > 1 {
                return self.files.get(program).cloned();
            }
            self.programs.get(program.to_str()?).cloned()
        }

        fn app(&self, app: &str) -> Option<PathBuf> {
            self.apps.get(app).cloned()
        }
    }

    fn program(name: &str, path: &str, args: &[&str]) -> Launch {
        Launch::Program {
            name: name.into(),
            program: path.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    const VS_CODE_BUNDLED: &str = "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code";

    #[test]
    fn automatic_takes_vs_code_when_it_is_installed() {
        let probe = Fake::default()
            .with_program("code")
            .with_program("cursor")
            .with_program("zed")
            .with_app("Zed.app");
        assert_eq!(choose("", &probe).unwrap(), program("Visual Studio Code", "/usr/local/bin/code", &[]));
    }

    #[test]
    fn automatic_takes_the_application_of_vs_code_without_its_command() {
        let probe = Fake::default().with_app("Visual Studio Code.app").with_program("cursor");
        assert_eq!(
            choose("  ", &probe).unwrap(),
            Launch::Bundle { name: "Visual Studio Code".into(), bundle: "com.microsoft.VSCode".into() }
        );
    }

    #[test]
    fn automatic_takes_the_command_inside_vs_code_when_it_is_not_in_path() {
        let probe = Fake::default().with_app("Visual Studio Code.app").with_file(VS_CODE_BUNDLED);
        assert_eq!(choose("", &probe).unwrap(), program("Visual Studio Code", VS_CODE_BUNDLED, &[]));
    }

    #[test]
    fn automatic_takes_the_next_known_editor_when_vs_code_is_missing() {
        let cursor = Fake::default().with_program("cursor").with_program("subl");
        assert_eq!(choose("", &cursor).unwrap(), program("Cursor", "/usr/local/bin/cursor", &[]));
        let zed = Fake::default().with_app("Zed.app").with_program("subl");
        assert_eq!(
            choose("", &zed).unwrap(),
            Launch::Bundle { name: "Zed".into(), bundle: "dev.zed.Zed".into() }
        );
    }

    #[test]
    fn automatic_falls_back_to_the_system_handler_when_no_editor_is_installed() {
        let launch = choose("", &Fake::default()).unwrap();
        assert_eq!(launch, Launch::System);
        assert_eq!(
            launch.command(Path::new("/work/api")),
            (PathBuf::from("/usr/bin/open"), vec!["/work/api".into()])
        );
    }

    #[test]
    fn a_known_editor_named_in_the_setting_is_used_when_installed() {
        let probe = Fake::default().with_app("Cursor.app").with_program("subl");
        assert_eq!(
            choose("cursor", &probe).unwrap(),
            Launch::Bundle { name: "Cursor".into(), bundle: "com.todesktop.230313mzl4w4u92".into() }
        );
    }

    #[test]
    fn a_custom_command_gets_its_arguments_and_the_folder_last() {
        let probe = Fake::default().with_program("my-ed");
        let launch = choose("my-ed --wait --profile 'work dir' \"two words\"", &probe).unwrap();
        assert_eq!(
            launch,
            program("my-ed", "/usr/local/bin/my-ed", &["--wait", "--profile", "work dir", "two words"])
        );
    }

    #[test]
    fn arguments_of_a_known_editor_need_its_command() {
        let app_only = Fake::default().with_app("Visual Studio Code.app");
        let error = choose("code --new-window", &app_only).unwrap_err().to_string();
        assert!(error.contains("`code` is not installed"), "{error}");
        let with_command = Fake::default().with_program("code").with_app("Visual Studio Code.app");
        let launch = choose("code --new-window", &with_command).unwrap();
        assert_eq!(launch, program("Visual Studio Code", "/usr/local/bin/code", &["--new-window"]));
    }

    #[test]
    fn a_missing_command_is_an_error_that_names_the_setting() {
        let error = choose("nope-editor --wait", &Fake::default()).unwrap_err().to_string();
        assert_eq!(
            error,
            "`nope-editor` is not installed or not found. Set the editor in Settings > General > Editor, \
             or `bcode config general set editor`."
        );
    }

    #[test]
    fn a_setting_with_an_unclosed_quote_is_an_error() {
        let error = choose("code \"new window", &Fake::default()).unwrap_err().to_string();
        assert!(error.contains("a quote is not closed"), "{error}");
        assert!(error.contains("Settings > General > Editor"), "{error}");
    }

    #[test]
    fn the_words_of_a_setting_are_split_like_a_shell_without_expanding_anything() {
        assert_eq!(split("code  --wait").unwrap(), ["code", "--wait"]);
        assert_eq!(split(r#"a"b c"d"#).unwrap(), ["ab cd"]);
        assert_eq!(split("'$HOME ; `x`' \\*").unwrap(), ["$HOME ; `x`", "*"]);
        assert_eq!(split(r#""say \"hi\" \\ \n""#).unwrap(), [r#"say "hi" \ \n"#]);
        assert_eq!(split("a\\ b").unwrap(), ["a b"]);
        assert_eq!(split("''").unwrap(), [""]);
        assert_eq!(split("").unwrap(), Vec::<String>::new());
        assert!(split("'open").is_err());
        assert!(split("\"open\\\"").is_err());
        assert!(split("ends\\").is_err());
    }

    #[test]
    fn the_folder_is_one_argument_even_with_spaces_and_signs() {
        let dir = Path::new("/work/my folder/it's $HOME;rm");
        let (program, args) = program("ed", "/bin/ed", &["--wait"]).command(dir);
        assert_eq!(program, PathBuf::from("/bin/ed"));
        assert_eq!(args, vec![OsString::from("--wait"), dir.as_os_str().to_owned()]);
    }

    #[test]
    fn a_command_opens_the_folder_it_is_given_as_its_argument() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("my folder 'x' $HOME; ok");
        std::fs::create_dir(&folder).unwrap();
        let out = dir.path().join("out.txt");
        let script = r#"printf '%s' "$1" > "$0""#;
        let launch = program("sh", "/bin/sh", &["-c", script, out.to_str().unwrap()]);
        run(&launch, &folder).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), folder.display().to_string());
    }

    #[test]
    fn a_custom_command_from_the_setting_runs_with_its_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a b");
        std::fs::create_dir(&folder).unwrap();
        let out = dir.path().join("out.txt");
        let setting = format!("/bin/sh -c 'printf %s \"$1\" > \"$0\"' '{}'", out.display());
        run(&choose(&setting, &System).unwrap(), &folder).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), folder.display().to_string());
    }

    #[test]
    fn a_command_that_fails_is_an_error_with_what_it_said() {
        let dir = tempfile::tempdir().unwrap();
        let launch = program("sh", "/bin/sh", &["-c", "echo 'no such thing' >&2; exit 3"]);
        let error = run(&launch, dir.path()).unwrap_err().to_string();
        assert!(error.contains("did not open"), "{error}");
        assert!(error.contains("no such thing"), "{error}");
        assert!(error.contains("Settings > General > Editor"), "{error}");
    }

    #[test]
    fn a_command_that_does_not_start_is_an_error() {
        let error = run(&program("ghost", "/nonexistent/ghost", &[]), Path::new("/tmp")).unwrap_err();
        assert!(error.to_string().contains("could not start"), "{error:#}");
    }
}
