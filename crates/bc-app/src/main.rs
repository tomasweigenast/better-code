//! The better-code desktop app: a window on the core, which owns the sessions.

mod agent_panel;
mod appearance;
mod arguments;
mod checks_view;
#[cfg(unix)]
mod command_line;
mod core;
#[cfg(feature = "driver")]
mod demo;
mod dialogs;
mod diff_pane;
mod editor;
mod empty;
#[cfg(any(test, feature = "driver"))]
mod fakes;
mod flow_view;
mod inbox;
mod memory_panel;
mod menus;
mod model;
mod motion;
mod names;
mod palette;
mod plan_panel;
mod project_dialog;
mod prose;
mod question_form;
mod review_focus;
mod review_panel;
mod review_window;
mod screen;
mod session_panel;
mod settings_panel;
mod sidebar;
mod sizes;
mod sound;
mod state_icon;
mod tasks_panel;
mod terminal_element;
mod terminal_view;
#[cfg(test)]
mod tests;
mod transcript;
mod updates;
mod usage_panel;
mod workflow_form;
mod workspace;

use std::sync::Arc;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::core::{Core, CoreLink, Link};
use crate::workspace::Workspace;

fn link() -> Arc<dyn Link> {
    #[cfg(feature = "driver")]
    if std::env::var_os("BC_DEMO").is_some() {
        return Arc::new(demo::Demo::new());
    }
    Arc::new(CoreLink::default())
}

/// The command and the release check: the demo uses temporary folders and
/// no network, the app the real ones.
#[cfg(unix)]
fn install_command_and_updates(cx: &mut App) {
    #[cfg(feature = "driver")]
    if std::env::var_os("BC_DEMO").is_some() {
        command_line::install(command_line::Installer::demo(), cx);
        cx.set_global(updates::Fetcher(std::sync::Arc::new(updates::demo_fetch)));
        return;
    }
    command_line::install(command_line::Installer::system(), cx);
    cx.set_global(updates::Fetcher(std::sync::Arc::new(updates::fetch)));
}

/// The sound of a new wait. The demo is silent, unless BC_DEMO_SOUND asks for it.
fn install_sound(cx: &mut App) {
    #[cfg(feature = "driver")]
    if std::env::var_os("BC_DEMO").is_some() && std::env::var_os("BC_DEMO_SOUND").is_none() {
        cx.set_global(sound::silent());
        return;
    }
    cx.set_global(sound::Alert(std::sync::Arc::new(sound::system)));
}

/// Everything but the window.
fn init(link: Arc<dyn Link>, cx: &mut App) {
    // The system asks for one to show notifications.
    cx.set_app_identity("dev.better-code.app", "better-code");
    gpui_kit::init(cx);
    appearance::init(cx);
    terminal_view::init(cx);
    workspace::register_panels(cx);
    menus::init(cx);
    let core = Core::start(link, cx);
    appearance::follow_core(&core, cx);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match arguments::answer(&args) {
        arguments::Answer::Open => {}
        arguments::Answer::Print(text) => return println!("{text}"),
        arguments::Answer::Fail(text) => {
            eprintln!("{text}");
            std::process::exit(2);
        }
    }
    gpui_kit::application().with_assets(appearance::AppAssets).run(move |cx| {
        init(link(), cx);
        #[cfg(unix)]
        install_command_and_updates(cx);
        install_sound(cx);
        cx.on_window_closed(|cx, id| {
            // A review window alone does not keep the app alive; the main one
            // closing takes the reviews with it, and the app.
            if review_window::closed(id, cx) {
                return;
            }
            review_window::close_all(cx);
            cx.quit();
        })
        .detach();
        cx.on_system_notification_response(|response, cx| {
            cx.activate(true);
            Workspace::show_notified(response.tag.to_string(), cx);
        });
        open_main(cx);
        cx.activate(true);
    });
}

/// How long the saved place of the main window may take to come from the core.
const WINDOW_WAIT: std::time::Duration = std::time::Duration::from_millis(1000);

/// Opens the main window where it was left. When the core does not answer in
/// time, it opens at the default place, and the saved place is then only kept.
fn open_main(cx: &mut App) {
    let opened = std::rc::Rc::new(std::cell::Cell::new(false));
    let (first, second) = (opened.clone(), opened);
    let loaded = sizes::load_window(sizes::WINDOW, cx);
    cx.spawn(async move |cx| {
        let saved = loaded.await;
        if !first.replace(true) {
            cx.update(|cx| open_main_window(saved, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(WINDOW_WAIT).await;
        if !second.replace(true) {
            cx.update(|cx| open_main_window(None, cx));
        }
    })
    .detach();
}

fn open_main_window(saved: Option<sizes::Saved>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(sizes::main_window_bounds(saved, cx)),
        window_min_size: Some(sizes::WINDOW_MIN),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(window, cx)))
        .detach_and_log_err(cx);
}
