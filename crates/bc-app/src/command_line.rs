//! The `bcode` command, from the app menu and from Settings > General: what it is
//! now, and the change to it. Reading the PATH of the login shell, planning and
//! running the change all happen in the background.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use bc_client::command::{self, Elevate, Place, Plan, Shadow, Status};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::SettingGroup;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::show_error;
use crate::names;
use crate::settings_panel::row;

/// Where the command goes and how it is run. Tests put it in a temporary
/// directory; the app uses the real one.
#[derive(Clone)]
pub struct Installer {
    pub place: Place,
    pub elevate: Arc<dyn Elevate>,
    /// The `bcode` that goes with this app, or why there is none.
    pub program: Result<PathBuf, String>,
    /// The login shell whose PATH a terminal has.
    pub shell: String,
    /// A PATH to use instead of the one of the shell (the demo's).
    pub path: Option<String>,
    /// What the command looks like, instead of reading the disk (the demo's).
    pub fake: Option<Read>,
}

impl Installer {
    /// The app's own: `/usr/local/bin/bcode`, the administrator prompt, the login shell.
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
    /// (default), `other` (somebody else's file at the link), `first` (another
    /// bcode comes first in the PATH) or `installed`.
    pub fn demo() -> Self {
        struct Refuse;
        impl Elevate for Refuse {
            fn run(&self, _: &[String]) -> command::Elevated {
                command::Elevated::Failed("the demo changes nothing".into())
            }
        }
        let place = Place::at("/demo/bin/bcode");
        let program = PathBuf::from("/demo/better-code.app/Contents/MacOS/bcode");
        let other = PathBuf::from("/demo/npm/lib/bcode");
        let (status, shadow) = match std::env::var("BC_DEMO_COMMAND").as_deref() {
            Ok("other") => (Status::Other { target: Some(other.clone()) }, Shadow::Other(other)),
            Ok("first") => (Status::Missing, Shadow::Other(PathBuf::from("/demo/npm/bin/bcode"))),
            Ok("installed") => {
                let status = Status::Ours { target: program.clone(), this_copy: true };
                (status, Shadow::Ours(place.link.clone()))
            }
            _ => (Status::Missing, Shadow::None),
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
/// else's `bcode`.
pub fn change(install: bool, window: &mut Window, cx: &mut App) {
    let (Some(entity), Some(setup)) = (entity(cx), setup(cx)) else {
        return window.push_notification(Notification::error("The bcode command is not available here"), cx);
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

/// The title, the text and the names in the question before a `bcode` is
/// replaced. The administrator is named only when the folder needs it.
fn replace_texts(place: &Place, other: &Status, needs_admin: bool) -> (String, String, Vec<String>) {
    let link = place.link.display().to_string();
    let backup = place.backup.display().to_string();
    let (what, mut names) = match other {
        Status::Other { target: Some(target) } => {
            let target = target.display().to_string();
            (format!("a link to {target}"), vec![target])
        }
        _ => ("a file".to_owned(), vec![]),
    };
    names.extend([link.clone(), backup.clone()]);
    let mut text =
        format!("It is {what}. It is kept as {backup} and put back when you uninstall the command.");
    if needs_admin {
        text.push_str(" If the folder needs it, macOS asks for the administrator password.");
    }
    ("Replace 'bcode' in Terminal?".to_owned(), text, names)
}

/// The text with its paths and names in bold, as the names of the app are.
fn emphasized(text: String, names: &[String], cx: &App) -> StyledText {
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    names::stand_out(text, &refs, cx)
}

/// The question before a `bcode` that is somebody else's is replaced.
fn ask(
    plan: Plan,
    other: Status,
    setup: Installer,
    entity: Entity<CommandLine>,
    window: &mut Window,
    cx: &mut App,
) {
    let (title, text, names) = replace_texts(&setup.place, &other, plan.needs_admin());
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (plan, setup, entity) = (plan.clone(), setup.clone(), entity.clone());
        let description = emphasized(text.clone(), &names, cx);
        alert.confirm().title(title.clone()).description(description).ok_text("Replace").on_ok(
            move |_, window, cx| {
                run(plan.clone(), true, setup.clone(), entity.clone(), window, cx);
                true
            },
        )
    });
}

/// The demo changes nothing. It shows the question that a change asks first.
/// The demo folder does not exist, so the administrator line is shown.
#[cfg(feature = "driver")]
fn demo_change(install: bool, setup: &Installer, window: &mut Window, cx: &mut App) {
    let other = setup
        .fake
        .as_ref()
        .and_then(|read| read.status.clone().ok())
        .filter(|s| matches!(s, Status::Other { .. }));
    match (install, other) {
        (true, Some(other)) => {
            let (title, text, names) = replace_texts(&setup.place, &other, true);
            window.open_alert_dialog(cx, move |alert, _, cx| {
                let description = emphasized(text.clone(), &names, cx);
                alert.confirm().title(title.clone()).description(description).ok_text("Replace").on_ok(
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
        // Where a terminal would run `bcode` now, if the PATH of the shell is known.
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
                                "'bcode' is in Terminal at {link}. The one that was there is kept at {backup}."
                            ),
                            (true, false) => format!("'bcode' is in Terminal at {link}."),
                            (false, true) => {
                                format!("'bcode' is out of Terminal. The one that was kept is back at {link}.")
                            }
                            (false, false) => "'bcode' is out of Terminal.".into(),
                        };
                        let warn = match shadow {
                            Some(Shadow::Other(path)) => {
                                format!(" Another bcode comes first in your PATH: {}.", path.display())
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

/// What the link is now, in words, and the paths in it.
pub fn status_text(read: &Read, place: &Place) -> (String, Vec<String>) {
    let link = place.link.display().to_string();
    let backup = place.backup.display().to_string();
    match &read.status {
        Err(e) => (format!("Unavailable: {e}"), vec![]),
        Ok(Status::Missing) => match &read.program {
            Ok(_) => {
                ("Not installed. A terminal does not get a bcode command from better-code.".into(), vec![])
            }
            Err(e) => (format!("Unavailable: {e}"), vec![]),
        },
        Ok(Status::Ours { this_copy: true, .. }) => {
            (format!("Installed at {link}. A terminal runs this copy of better-code."), vec![link])
        }
        Ok(Status::Ours { target, this_copy: false }) => {
            let target = target.display().to_string();
            (
                format!(
                    "Installed, but it points to another copy of better-code: {target}. Install again to point it here."
                ),
                vec![target],
            )
        }
        Ok(Status::Other { target: Some(target) }) => {
            let target = target.display().to_string();
            (
                format!(
                    "{link} is another program, a link to {target}. Install keeps it as {backup} and puts it back on uninstall."
                ),
                vec![link, target, backup],
            )
        }
        Ok(Status::Other { target: None }) => (
            format!(
                "{link} is a file of another program. Install keeps it as {backup} and puts it back on uninstall."
            ),
            vec![link, backup],
        ),
    }
}

/// What is wrong with the command in a terminal, if anything: another `bcode`
/// first in the PATH, or the installed link not in the PATH at all. None when
/// all is well, and then the Settings row is not shown.
pub fn shadow_warning(read: &Read, place: &Place) -> Option<(String, Vec<String>)> {
    let installed = matches!(read.status, Ok(Status::Ours { .. }));
    match &read.shadow {
        Some(Shadow::Other(path)) => {
            let path = path.display().to_string();
            Some((
                format!(
                    "Another bcode comes first in your PATH: {path}. A terminal runs that one, not better-code's."
                ),
                vec![path],
            ))
        }
        Some(Shadow::None) if installed => {
            let dir = place.link.parent().map(|d| d.display().to_string()).unwrap_or_default();
            Some((format!("{dir} is not in your PATH, so a terminal does not find bcode."), vec![dir]))
        }
        _ => None,
    }
}

/// The group in Settings > General: the state, and the buttons that change it.
/// The row about another `bcode` is shown only when something is wrong.
pub fn settings_group(cx: &App) -> SettingGroup {
    let (read, busy) = state(cx).unwrap_or((None, false));
    let place = setup(cx).map(|s| s.place).unwrap_or_else(Place::system);
    let (status, status_names) =
        read.as_ref().map(|r| status_text(r, &place)).unwrap_or_else(|| ("Checking…".into(), vec![]));
    let warning = read.as_ref().and_then(|r| shadow_warning(r, &place));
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
    // The state is shown only when it matters: installed, another one, or unavailable.
    let show_status =
        read.as_ref().is_some_and(|r| !(matches!(r.status, Ok(Status::Missing)) && r.program.is_ok()));
    let state_row = row("Use bcode in your terminal", move |window, cx| {
        let muted = cx.theme().muted_foreground;
        let mut column = v_flex().items_end().gap_2().child(buttons(window, cx)).child(
            div()
                .max_w(px(420.))
                .text_sm()
                .text_color(muted)
                .child("Optional. Sessions in the app already have it."),
        );
        if show_status {
            column = column.child(div().max_w(px(420.)).text_sm().text_color(muted).child(emphasized(
                status.clone(),
                &status_names,
                cx,
            )));
        }
        column
    });
    let mut items = vec![state_row];
    if let Some((text, names)) = warning {
        items.push(row("Which bcode runs", move |_, cx| {
            let muted = cx.theme().muted_foreground;
            div().max_w(px(420.)).text_sm().text_color(muted).child(emphasized(text.clone(), &names, cx))
        }));
    }
    SettingGroup::new().title("Command line").items(items)
}

#[cfg(test)]
mod tests {
    use bc_client::command::{Shadow, Status};

    use super::{Read, shadow_warning, status_text};
    use bc_client::command::Place;

    fn read(status: Status, shadow: Option<Shadow>) -> Read {
        Read {
            program: Ok("/a/better-code.app/Contents/MacOS/bcode".into()),
            status: Ok(status),
            shadow,
            kept: false,
        }
    }

    #[test]
    fn says_what_the_link_is() {
        let place = Place::at("/x/bin/bcode");
        let (text, names) = status_text(&read(Status::Missing, None), &place);
        assert!(text.starts_with("Not installed"));
        assert!(names.is_empty());
        let mine = Status::Ours { target: "/a/better-code.app/Contents/MacOS/bcode".into(), this_copy: true };
        assert!(status_text(&read(mine, None), &place).0.contains("this copy"));
        let other = Status::Other { target: Some("/npm/bcode".into()) };
        let (text, names) = status_text(&read(other, None), &place);
        assert!(text.contains("keeps it as /x/bin/bcode.before-better-code"));
        assert!(names.contains(&"/x/bin/bcode.before-better-code".to_owned()));
    }

    #[test]
    fn warns_only_when_something_is_wrong() {
        let place = Place::at("/x/bin/bcode");
        let mine = Status::Ours { target: "/a/better-code.app/Contents/MacOS/bcode".into(), this_copy: true };
        assert!(
            shadow_warning(&read(mine.clone(), Some(Shadow::Ours("/x/bin/bcode".into()))), &place).is_none()
        );
        assert!(shadow_warning(&read(Status::Missing, Some(Shadow::None)), &place).is_none());
        let (text, _) =
            shadow_warning(&read(Status::Missing, Some(Shadow::Other("/npm/bcode".into()))), &place)
                .expect("another bcode comes first");
        assert!(text.contains("comes first in your PATH"));
        let (text, names) = shadow_warning(&read(mine, Some(Shadow::None)), &place).expect("not in the PATH");
        assert!(text.contains("is not in your PATH"));
        assert_eq!(names, vec!["/x/bin".to_owned()]);
    }
}
