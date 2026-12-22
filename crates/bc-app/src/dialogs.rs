//! Small dialogs: names, confirmations, about.

use bc_proto::Request;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{Cancel, Confirm, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable, WindowExt};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::model;

/// Asks for a name and sends the request made with it.
pub fn rename(
    title: &'static str,
    name: &str,
    optional: bool,
    window: &mut Window,
    cx: &mut App,
    request: impl Fn(String) -> Request + 'static,
) {
    let input = cx.new(|cx| {
        InputState::new(window, cx).default_value(name.to_owned()).placeholder(if optional {
            "Automatic"
        } else {
            "Name"
        })
    });
    input.update(cx, |input, cx| input.focus(window, cx));
    let request = std::rc::Rc::new(request);
    window.open_dialog(cx, move |dialog, window, cx| {
        let name = input.read(cx).value().trim().to_owned();
        let valid = optional || !name.is_empty();
        let request = request.clone();
        dialog
            .w(rems(26.).to_pixels(window.rem_size()))
            .title(title)
            .child(div().pt_2().child(Input::new(&input).id("name").aria_label("Name")))
            .on_ok(move |_, window, cx| {
                if valid {
                    Core::send(request(name.clone()), window, cx);
                }
                valid
            })
            .footer(footer("Rename", valid))
    });
}

/// The buttons of a form; Enter and Escape do the same.
pub fn footer(commit: &'static str, enabled: bool) -> DialogFooter {
    DialogFooter::new()
        .child(
            Button::new("cancel")
                .label("Cancel")
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx)),
        )
        .child(
            Button::new("commit")
                .primary()
                .label(commit)
                .disabled(!enabled)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Confirm { secondary: false }), cx)),
        )
}

/// Asks before sending a request that ends or forgets something.
pub fn confirm(
    title: String,
    consequence: &'static str,
    action: &'static str,
    request: Request,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let request = request.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(consequence)
            .ok_text(action)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                Core::send(request.clone(), window, cx);
                true
            })
    });
}

pub fn about(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert.title("better-code").description(format!("Version {}", env!("CARGO_PKG_VERSION")))
    });
}

/// Ends the sessions and the core, and then the app.
pub fn quit_and_stop(window: &mut Window, cx: &mut App) {
    let stop = |window: &mut Window, cx: &mut App| {
        Core::perform(Request::Shutdown { force: true }, window, cx, |_, _, cx| cx.quit());
    };
    let Some(running) = model::running(&Core::global(cx).read(cx).snapshot) else { return stop(window, cx) };
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .confirm()
            .title(format!("Stop {running} and quit?"))
            .description(
                "Claude sessions continue the next time. What runs in shells and the work of agents is lost.",
            )
            .ok_text("Stop and quit")
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                stop(window, cx);
                true
            })
    });
}
