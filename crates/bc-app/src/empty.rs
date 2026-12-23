//! What the window says when there is no tab to show.

use bc_proto::ProjectId;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Connection, Core, restart_summary};
use crate::menus::{NewClaudeSession, NewProject, NewShell};

/// With a name for what it says, which changes when that does.
pub fn render(core: &Core, project: Option<ProjectId>) -> (ElementId, Empty) {
    if !core.is_loaded() {
        return match &core.connection {
            Connection::OtherVersion => {
                let about = restart_summary(&core.impact());
                let hint = format!(
                    "The background process that runs your sessions is of another version. \
                     Restart it to go on. {about}"
                );
                let view = message(IconName::RefreshCw, "better-code was updated", hint);
                ("other-version".into(), view.content(EmptyContent::new().child(restart_button().primary())))
            }
            Connection::Lost(reason) => {
                let hint = format!("{reason}. Trying again…");
                ("lost".into(), message(IconName::Unplug, "Can not reach the core", hint))
            }
            _ => {
                let hint = "Starting the better-code core.".into();
                ("connecting".into(), message(IconName::Unplug, "Connecting…", hint))
            }
        };
    }
    let Some(project) = project.and_then(|id| core.snapshot.project(id)) else {
        let hint = "A project is one or more folders that you work on together. \
                    Create one, or drop its folders here.";
        let new =
            Button::new("empty-new-project").primary().label("New project…").on_click(|_, window, cx| {
                window.dispatch_action(Box::new(NewProject), cx);
            });
        let view = message(IconName::FolderPlus, "No projects yet", hint.into());
        return ("no-projects".into(), view.content(EmptyContent::new().child(new)));
    };
    let has_sessions = core.snapshot.sessions.iter().any(|s| s.project == project.id);
    let hint = match has_sessions {
        true => "Choose a session in the sidebar, or start another one.",
        false => "This project has no sessions yet.",
    };
    let view = message(IconName::SquareTerminal, project.name.clone(), hint.into()).content(
        EmptyContent::new().child(
            h_flex()
                .gap_2()
                .child(action("empty-claude", "New Claude session", &NewClaudeSession).primary())
                .child(action("empty-shell", "New shell", &NewShell)),
        ),
    );
    (("project", project.id as u64).into(), view)
}

pub fn restart_button() -> Button {
    Button::new("restart-core").label("Restart it").on_click(|_, window, cx| Core::ask_restart(window, cx))
}

fn action(id: &'static str, label: &'static str, action: &dyn Action) -> Button {
    let run = action.boxed_clone();
    Button::new(id).label(label).on_click(move |_, window, cx| window.dispatch_action(run.boxed_clone(), cx))
}

fn message(icon: IconName, title: impl Into<SharedString>, description: String) -> Empty {
    Empty::new().size_full().header(
        EmptyHeader::new()
            .media(EmptyMedia::new().with_variant(EmptyMediaVariant::Icon).child(Icon::new(icon)))
            .title(EmptyTitle::new().child(title.into()))
            .description(EmptyDescription::new().child(description)),
    )
}
