//! Small dialogs: names, confirmations, about.

use bc_proto::{Cleaned, Kept, Origin, PlanId, Reply, Request};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{Cancel, Confirm, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::model;
use crate::names;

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

/// Asks for the command of the editor. Empty is Automatic, so anything goes;
/// `request` gets the text as it was typed.
pub fn editor_command(
    current: &str,
    window: &mut Window,
    cx: &mut App,
    request: impl Fn(String) -> Request + 'static,
) {
    let input =
        cx.new(|cx| InputState::new(window, cx).default_value(current.to_owned()).placeholder("Automatic"));
    input.update(cx, |input, cx| input.focus(window, cx));
    let request = std::rc::Rc::new(request);
    window.open_dialog(cx, move |dialog, window, cx| {
        let text = input.read(cx).value().trim().to_owned();
        let request = request.clone();
        let muted = cx.theme().muted_foreground;
        let hint = "The program and its arguments, for example `code --new-window`. The folder is added last. \
                    Empty is Automatic: VS Code if installed, then Cursor, Zed or Sublime Text, else Finder.";
        dialog
            .w(rems(26.).to_pixels(window.rem_size()))
            .title("Editor command")
            .child(
                v_flex()
                    .pt_2()
                    .gap_2()
                    .child(Input::new(&input).id("editor").aria_label("Editor command"))
                    .child(div().text_sm().text_color(muted).child(hint)),
            )
            .on_ok(move |_, window, cx| {
                Core::send(request(text.clone()), window, cx);
                true
            })
            .footer(footer("Save", true))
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

/// Removes the worktrees and the branches of the stages of a plan, and says
/// what stayed because it is nowhere else.
pub fn clean_plan(id: &PlanId, title: &str, window: &mut Window, cx: &mut App) {
    let (id, title) = (id.clone(), title.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (id, asked) = (id.clone(), title.clone());
        alert
            .confirm()
            .title(format!("Clean up “{title}”?"))
            .description(
                "Removes the worktrees and the branches of its stages. The ones with work that is nowhere \
                 else stay.",
            )
            .ok_text("Clean up")
            .on_ok(move |_, window, cx| {
                clean(&id, &asked, false, window, cx);
                true
            })
    });
}

fn clean(id: &PlanId, title: &str, force: bool, window: &mut Window, cx: &mut App) {
    let (id, title) = (id.clone(), title.to_owned());
    let request = Request::CleanPlan { origin: Origin::default(), plan: id.clone(), force };
    Core::perform(request, window, cx, move |reply, window, cx| {
        let Reply::Cleaned(cleaned) = reply else { return };
        if cleaned.kept.is_empty() && cleaned.lost.is_empty() {
            let done = Notification::success(format!("The worktrees and branches of “{title}” are gone"));
            return window.push_notification(done, cx);
        }
        show_cleaned(Some(id), &title, cleaned, window, cx);
    });
}

/// What was kept, which can be deleted anyway if the plan is still there, or
/// what was lost, which can still be recovered by its commit.
fn show_cleaned(plan: Option<PlanId>, title: &str, cleaned: Cleaned, window: &mut Window, cx: &mut App) {
    let title = title.to_owned();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let kept = !cleaned.kept.is_empty();
        let (rows, about) = match kept {
            true => (&cleaned.kept, "This work is nowhere else, so it stayed:"),
            false => (&cleaned.lost, "These branches are gone. Their commits can still be recovered:"),
        };
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let row = |kept: &Kept| {
            let at = match (&kept.worktree, &kept.commit) {
                (Some(path), _) => format!("not committed, in {}", model::short_path(path)),
                (None, Some(commit)) => model::plan::short(commit).to_owned(),
                (None, None) => String::new(),
            };
            v_flex()
                .child(names::stand_out(
                    format!("{} · {}", kept.repo, kept.branch),
                    &[&kept.repo, &kept.branch],
                    cx,
                ))
                .child(div().text_xs().font_family(mono.clone()).text_color(muted).child(at))
        };
        let list = v_flex()
            .id("cleaned")
            .test_support()
            .gap_2()
            .text_sm()
            .child(div().text_color(muted).child(about))
            .children(rows.iter().map(row));
        let list = list.max_h(rems(20.)).overflow_y_scroll();
        let dialog = alert.child(list);
        match plan.clone().filter(|_| kept) {
            Some(id) => {
                let asked = title.clone();
                dialog
                    .confirm()
                    .title(format!("Not everything of “{title}” was removed"))
                    .cancel_text("Keep it")
                    .ok_text("Delete it anyway")
                    .ok_variant(ButtonVariant::Danger)
                    .on_ok(move |_, window, cx| {
                        clean(&id, &asked, true, window, cx);
                        true
                    })
            }
            None => dialog.title(match kept {
                true => format!("Some branches of “{title}” stayed"),
                false => format!("“{title}” was cleaned up"),
            }),
        }
    });
}

/// Forgets a plan, after cleaning it up.
pub fn remove_plan(id: &PlanId, title: &str, window: &mut Window, cx: &mut App) {
    let (id, title) = (id.clone(), title.to_owned());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (id, removed) = (id.clone(), title.clone());
        alert
            .confirm()
            .title(format!("Remove “{title}”?"))
            .description(
                "It leaves the list, with its worktrees and the branches of its stages. The branches with \
                 work that is nowhere else stay in the repository.",
            )
            .ok_text("Remove")
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                let title = removed.clone();
                let request =
                    Request::RemovePlan { origin: Origin::default(), plan: id.clone(), force: false };
                Core::perform(request, window, cx, move |reply, window, cx| {
                    if let Reply::Cleaned(cleaned) = reply
                        && !cleaned.kept.is_empty()
                    {
                        show_cleaned(None, &title, cleaned, window, cx);
                    }
                });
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
