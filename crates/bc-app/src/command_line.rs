//! The `bc` command, from the app menu and from Settings > General: what it is
//! now, and the change to it. Reading the PATH of the login shell, planning and
//! running the change all happen in the background.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bc_client::command::{self, Elevate, Place, Plan, Shadow, Status};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::SettingGroup;
use gpui_kit::component::{Disableable, Sizable, WindowExt};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::show_error;
use crate::settings_panel::row;

/// Where the command goes and how it is run. Tests put it in a temporary
/// directory; the app uses the real one.
#[derive(Clone)]
pub struct Installer {
    pub place: Place,
    pub elevate: Arc<dyn Elevate>,
    /// The `bc` that goes with this app, or why there is none.
    pub program: Result<PathBuf, String>,
    /// The login shell whose PATH a terminal has.
    pub shell: String,
    /// A PATH to use instead of the one of the shell (the demo's).
    pub path: Option<String>,
    /// What the command looks like, instead of reading the disk (the demo's).
    pub fake: Option<Read>,
}

impl Installer {
    /// The app's own: `/usr/local/bin/bc`, the administrator prompt, the login shell.
    pub fn system() -> Self {
        Self {
            place: Place::system(),
            elevate: Arc::new(command::Osascript),
            program: bc_client::bc_program().map_err(|e| format!("{e:#}")),
            shell: std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/zsh".into()),
            path: None,
            fake: None,
        }
    }
}

#[cfg(feature = "driver")]
impl Installer {
    /// The demo: nothing exists at the fake paths, nothing is ever run, and the
    /// PATH is fixed. `BC_DEMO_COMMAND` picks the state shown: `missing`
    /// (default), `other` (somebody else's bc at the link), `first` (another
    /// bc comes first in the PATH) or `installed`.
    pub fn demo() -> Self {
        struct Refuse;
        impl Elevate for Refuse {
            fn run(&self, _: &[String]) -> command::Elevated {
                command::Elevated::Failed("the demo changes nothing".into())
            }
        }
        let place = Place::at("/demo/bin/bc");
        let program = PathBuf::from("/demo/better-code.app/Contents/MacOS/bc");
        let other = PathBuf::from("/demo/npm/lib/bc");
        let (status, shadow) = match std::env::var("BC_DEMO_COMMAND").as_deref() {
            Ok("other") => (Status::Other { target: Some(other.clone()) }, Shadow::Other(other)),
            Ok("first") => (Status::Missing, Shadow::Other(PathBuf::from("/demo/npm/bin/bc"))),
            Ok("installed") => {
                let status = Status::Ours { target: program.clone(), this_copy: true };
                (status, Shadow::Ours(place.link.clone()))
            }
            _ => (Status::Missing, Shadow::Other(PathBuf::from("/usr/bin/bc"))),
        };
        let fake =
            Read { program: Ok(program.clone()), status: Ok(status), shadow: Some(shadow), kept: false };
        Self {
            place,
            elevate: Arc::new(Refuse),
            program: Ok(program),
            shell: "/bin/sh".into(),
            path: Some("/demo/bin:/usr/bin:/bin".into()),
            fake: Some(fake),
        }
    }
}

/// What was read from the disk and the PATH.
#[derive(Clone, Debug)]
pub struct Read {
    pub program: Result<PathBuf, String>,
    pub status: Result<Status, String>,
    /// None when the PATH of the login shell could not be read.
    pub shadow: Option<Shadow>,
    /// Whether the one that was at the link is kept, to be put back.
    pub kept: bool,
}

pub struct CommandLine {
    read: Option<Read>,
    /// A change is running: nothing else is started meanwhile.
    busy: bool,
}

struct CommandGlobal(Entity<CommandLine>);
impl gpui_kit::Global for CommandGlobal {}

struct SetupGlobal(Installer);
impl gpui_kit::Global for SetupGlobal {}

/// Makes the command known to the app. Reads it at once.
pub fn install(setup: Installer, cx: &mut App) {
    let entity = cx.new(|_| CommandLine { read: None, busy: false });
    cx.set_global(CommandGlobal(entity));
    cx.set_global(SetupGlobal(setup));
    refresh(cx);
}

/// The state, to be watched.
pub fn entity(cx: &App) -> Option<Entity<CommandLine>> {
    cx.try_global::<CommandGlobal>().map(|g| g.0.clone())
}

fn setup(cx: &App) -> Option<Installer> {
    cx.try_global::<SetupGlobal>().map(|s| s.0.clone())
}

/// The last reading, and whether a change runs.
pub fn state(cx: &App) -> Option<(Option<Read>, bool)> {
    let entity = entity(cx)?;
    let state = entity.read(cx);
    Some((state.read.clone(), state.busy))
}

/// Reads the state again, in the background.
pub fn refresh(cx: &mut App) {
    let (Some(entity), Some(setup)) = (entity(cx), setup(cx)) else { return };
    let reading = cx.background_spawn(async move { read(&setup) });
    cx.spawn(async move |cx| {
        let read = reading.await;
        entity.update(cx, |state, cx| {
            state.read = Some(read);
            cx.notify();
        });
    })
    .detach();
}

fn read(setup: &Installer) -> Read {
    if let Some(fake) = &setup.fake {
        return fake.clone();
    }
    let program = setup.program.clone();
    let status = match &program {
        Ok(program) => command::status(&setup.place, program).map_err(|e| format!("{e:#}")),
        Err(e) => Err(e.clone()),
    };
    let path = setup.path.clone().or_else(|| command::login_path(&setup.shell));
    let shadow = program
        .as_ref()
        .ok()
        .and_then(|program| path.map(|path| command::first_bc(&path, &setup.place, program)));
    let kept = setup.place.backup.symlink_metadata().is_ok();
    Read { program, status, shadow, kept }
}

/// The plan of a change, made in the background: it may need the disk only.
fn plan(setup: &Installer, install: bool) -> Result<Plan> {
    match install {
        true => {
            let program = setup.program.clone().map_err(|e| anyhow!(e))?;
            command::install_plan(&setup.place, &program)
        }
        false => command::uninstall_plan(&setup.place),
    }
}

/// Installs or uninstalls the command. Asks first when it replaces somebody
/// else's `bc`.
pub fn change(install: bool, window: &mut Window, cx: &mut App) {
    let (Some(entity), Some(setup)) = (entity(cx), setup(cx)) else {
        return window.push_notification(Notification::error("The bc command is not available here"), cx);
    };
    if entity.read(cx).busy {
        return;
    }
    if setup.fake.is_some() {
        return demo_change(install, &setup, window, cx);
    }
    let planning = setup.clone();
    let planned = cx.background_spawn(async move { plan(&planning, install) });
    window
        .spawn(cx, async move |cx| {
            let planned = planned.await;
            let _ = cx.update(|window, cx| match planned {
                Err(e) => show_error(&e, window, cx),
                Ok(plan) => match plan.replaces.clone() {
                    Some(other) => ask(plan, other, setup, entity, window, cx),
                    None => run(plan, install, setup, entity, window, cx),
                },
            });
        })
        .detach();
}

/// The title and the text of the question before a `bc` is replaced.
fn replace_texts(place: &Place, other: &Status) -> (String, String) {
    let link = place.link.display();
    let backup = place.backup.display();
    let what = match other {
        Status::Other { target: Some(target) } => format!("a link to {}", target.display()),
        _ => "a file".into(),
    };
    let text = format!(
        "It is {what}. It is kept as {backup} and put back when you uninstall the command. The \
         calculator of macOS, /usr/bin/bc, is not touched: better-code's bc comes first in your PATH. \
         If the folder needs it, macOS asks for the administrator password."
    );
    (format!("Replace the bc at {link}?"), text)
}

/// The question before a `bc` that is somebody else's is replaced.
fn ask(
    plan: Plan,
    other: Status,
    setup: Installer,
    entity: Entity<CommandLine>,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, description) = replace_texts(&setup.place, &other);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (plan, setup, entity) = (plan.clone(), setup.clone(), entity.clone());
        alert.confirm().title(title.clone()).description(description.clone()).ok_text("Replace").on_ok(
            move |_, window, cx| {
                run(plan.clone(), true, setup.clone(), entity.clone(), window, cx);
                true
            },
        )
    });
}

/// The demo changes nothing. It shows the question that a change asks first.
#[cfg(feature = "driver")]
fn demo_change(install: bool, setup: &Installer, window: &mut Window, cx: &mut App) {
    let other = setup
        .fake
        .as_ref()
        .and_then(|read| read.status.clone().ok())
        .filter(|s| matches!(s, Status::Other { .. }));
    match (install, other) {
        (true, Some(other)) => {
            let (title, text) = replace_texts(&setup.place, &other);
            window.open_alert_dialog(cx, move |alert, _, _| {
                alert.confirm().title(title.clone()).description(text.clone()).ok_text("Replace").on_ok(
                    |_, window, cx| {
                        window.push_notification(Notification::success("The demo changes nothing."), cx);
                        true
                    },
                )
            });
        }
        _ => window.push_notification(Notification::success("The demo changes nothing."), cx),
    }
}

#[cfg(not(feature = "driver"))]
fn demo_change(_: bool, _: &Installer, _: &mut Window, _: &mut App) {}

/// Runs the plan in the background and says how it went.
fn run(
    plan: Plan,
    install: bool,
    setup: Installer,
    entity: Entity<CommandLine>,
    window: &mut Window,
    cx: &mut App,
) {
    entity.update(cx, |state, cx| {
        state.busy = true;
        cx.notify();
    });
    let link = setup.place.link.display().to_string();
    let backup = setup.place.backup.display().to_string();
    let restores = plan.restores;
    let running = setup.clone();
    let done = cx.background_spawn(async move {
        let done = command::apply(&plan, running.elevate.as_ref())?;
        // Where a terminal would run `bc` now, if the PATH of the shell is known.
        let shadow = running.program.as_ref().ok().and_then(|program| {
            command::login_path(&running.shell).map(|p| command::first_bc(&p, &running.place, program))
        });
        Ok::<_, anyhow::Error>((done, shadow))
    });
    window
        .spawn(cx, async move |cx| {
            let result = done.await;
            entity.update(cx, |state, cx| {
                state.busy = false;
                cx.notify();
            });
            let _ = cx.update(|window, cx| {
                match result {
                    Err(e) => show_error(&e, window, cx),
                    // Cancelled at the administrator prompt: nothing to shout about.
                    Ok((false, _)) => {
                        window.push_notification(Notification::success("Nothing was changed."), cx);
                    }
                    Ok((true, shadow)) => {
                        let text = match (install, restores) {
                            (true, true) => format!(
                                "bc is installed at {link}. The one that was there is kept at {backup}."
                            ),
                            (true, false) => format!("bc is installed at {link}."),
                            (false, true) => {
                                format!("bc is removed. The one that was kept is back at {link}.")
                            }
                            (false, false) => "bc is removed.".into(),
                        };
                        let warn = match shadow {
                            Some(Shadow::Other(path)) if path != std::path::Path::new("/usr/bin/bc") => {
                                format!(" Another bc comes first in your PATH: {}.", path.display())
                            }
                            _ => String::new(),
                        };
                        window.push_notification(Notification::success(format!("{text}{warn}")), cx);
                    }
                }
                refresh(cx);
            });
        })
        .detach();
}

/// What the link is now, in words.
pub fn status_text(read: &Read, place: &Place) -> String {
    let link = place.link.display();
    match &read.status {
        Err(e) => format!("Unavailable: {e}"),
        Ok(Status::Missing) => match &read.program {
            Ok(_) => "Not installed. A terminal does not get a bc command from better-code.".into(),
            Err(e) => format!("Unavailable: {e}"),
        },
        Ok(Status::Ours { this_copy: true, .. }) => {
            format!("Installed at {link}. A terminal runs this copy of better-code.")
        }
        Ok(Status::Ours { target, this_copy: false }) => format!(
            "Installed, but it points to another copy of better-code: {}. Install again to point it here.",
            target.display()
        ),
        Ok(Status::Other { target: Some(target) }) => format!(
            "{link} is another program, a link to {}. Install keeps it as {} and puts it back on uninstall.",
            target.display(),
            place.backup.display()
        ),
        Ok(Status::Other { target: None }) => format!(
            "{link} is a file of another program. Install keeps it as {} and puts it back on uninstall.",
            place.backup.display()
        ),
    }
}

/// Which `bc` a terminal runs, in words.
pub fn shadow_text(read: &Read) -> String {
    match &read.shadow {
        None => "Could not read the PATH of your login shell.".into(),
        Some(Shadow::None) => "No bc is in your PATH.".into(),
        Some(Shadow::Ours(path)) => format!("A terminal runs {}, better-code's bc.", path.display()),
        Some(Shadow::Other(path)) if path == std::path::Path::new("/usr/bin/bc") => format!(
            "A terminal runs {}, the calculator of macOS. Install the command to run better-code's bc \
             first: the calculator stays at that path.",
            path.display()
        ),
        Some(Shadow::Other(path)) => format!(
            "Another bc comes first in your PATH: {}. A terminal runs that one, not better-code's.",
            path.display()
        ),
    }
}

/// The group in Settings > General: the state, and the buttons that change it.
pub fn settings_group(cx: &App) -> SettingGroup {
    let (read, busy) = state(cx).unwrap_or((None, false));
    let place = setup(cx).map(|s| s.place).unwrap_or_else(Place::system);
    let status = read.as_ref().map(|r| status_text(r, &place)).unwrap_or_else(|| "Checking…".into());
    let shadow = read.as_ref().map(shadow_text).unwrap_or_else(|| "Checking…".into());
    let (install, uninstall) = match &read {
        Some(Read { status: Ok(status), program: Ok(_), kept, .. }) => (
            !matches!(status, Status::Ours { this_copy: true, .. }),
            matches!(status, Status::Ours { .. }) || (matches!(status, Status::Missing) && *kept),
        ),
        _ => (false, false),
    };
    let buttons = move |_: &mut Window, _: &mut App| {
        let mut row = gpui_kit::component::h_flex().gap_2();
        if install {
            row = row.child(
                Button::new("command-install")
                    .label("Install")
                    .primary()
                    .small()
                    .disabled(busy)
                    .on_click(|_, window, cx| change(true, window, cx)),
            );
        }
        if uninstall {
            row = row.child(
                Button::new("command-uninstall")
                    .label("Uninstall")
                    .outline()
                    .small()
                    .disabled(busy)
                    .on_click(|_, window, cx| change(false, window, cx)),
            );
        }
        row
    };
    SettingGroup::new().title("Command line").items([
        row("bc in the terminal", buttons).description(status),
        row("Which bc runs", |_, _| div()).description(shadow),
    ])
}

#[cfg(test)]
mod tests {
    use bc_client::command::{Shadow, Status};

    use super::{Read, shadow_text, status_text};
    use bc_client::command::Place;

    #[test]
    fn says_what_the_link_is() {
        let place = Place::at("/x/bin/bc");
        let read = |status| Read {
            program: Ok("/a/better-code.app/Contents/MacOS/bc".into()),
            status: Ok(status),
            shadow: None,
            kept: false,
        };
        assert!(status_text(&read(Status::Missing), &place).starts_with("Not installed"));
        let mine = Status::Ours { target: "/a/better-code.app/Contents/MacOS/bc".into(), this_copy: true };
        assert!(status_text(&read(mine), &place).contains("this copy"));
        let other = Status::Other { target: Some("/npm/bc".into()) };
        assert!(status_text(&read(other), &place).contains("keeps it as /x/bin/bc.before-better-code"));
    }

    #[test]
    fn says_which_bc_a_terminal_runs() {
        let read = |shadow| Read {
            program: Err(String::new()),
            status: Ok(Status::Missing),
            shadow: Some(shadow),
            kept: false,
        };
        assert!(
            shadow_text(&read(Shadow::Other("/usr/bin/bc".into()))).contains("calculator stays at that path")
        );
        assert!(shadow_text(&read(Shadow::Other("/npm/bc".into()))).contains("comes first in your PATH"));
        assert_eq!(shadow_text(&read(Shadow::None)), "No bc is in your PATH.");
    }
}
