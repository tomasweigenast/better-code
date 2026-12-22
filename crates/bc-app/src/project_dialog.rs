//! The dialog that creates a project.

use std::path::PathBuf;

use bc_proto::{NewFolder, Reply, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};
use crate::dialogs::footer;
use crate::menus::pick_folders;
use crate::model;
use crate::workspace::Workspace;

pub struct ProjectForm {
    name: Entity<InputState>,
    /// The name follows the first folder until the user writes one.
    suggested: String,
    /// The first one is the primary.
    folders: Vec<PathBuf>,
    /// Why the last attempt failed.
    error: Option<SharedString>,
    creating: bool,
    _subscription: Subscription,
}

pub fn open(paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let form = cx.new(|cx| ProjectForm::new(window, cx));
    form.update(cx, |form, cx| {
        form.add(paths, window, cx);
        form.name.update(cx, |name, cx| name.focus(window, cx));
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let submit = form.clone();
        dialog
            .w(rems(34.).to_pixels(window.rem_size()))
            .title("New project")
            .child(form.clone())
            .on_ok(move |_, window, cx| {
                submit.update(cx, |form, cx| form.submit(window, cx));
                // It closes when the core has created it.
                false
            })
            .footer(footer("Create project", form.read(cx).is_valid(cx)))
    });
}

impl ProjectForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Project name"));
        // The buttons of the dialog depend on the form.
        let subscription = cx.subscribe_in(&name, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                cx.notify();
                window.refresh();
            }
        });
        Self {
            name,
            suggested: String::new(),
            folders: vec![],
            error: None,
            creating: false,
            _subscription: subscription,
        }
    }

    fn name(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn is_valid(&self, cx: &App) -> bool {
        !self.creating && !self.folders.is_empty() && !self.name(cx).is_empty()
    }

    fn add(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.is_dir());
        model::add_folders(&mut self.folders, folders);
        self.error =
            files.first().map(|file| format!("“{}” is not a folder.", model::folder_name(file)).into());
        self.folders_changed(window, cx);
    }

    fn folders_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let suggested = self.folders.first().map(|p| model::folder_name(p)).unwrap_or_default();
        if self.name.read(cx).value() == self.suggested {
            self.name.update(cx, |name, cx| name.set_value(suggested.clone(), window, cx));
            self.suggested = suggested;
        }
        cx.notify();
        window.refresh();
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = pick_folders(cx);
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            // Fails when the dialog was closed meanwhile.
            let _ = this.update_in(cx, |this, window, cx| match picked {
                Ok(paths) => this.add(paths, window, cx),
                Err(e) => show_error(&e, window, cx),
            });
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_valid(cx) {
            self.error = Some(match self.folders.is_empty() {
                true => "Add at least one folder.".into(),
                false => "Write a name.".into(),
            });
            return cx.notify();
        }
        let folders = self.folders.iter().map(|path| NewFolder { path: path.clone(), alias: None }).collect();
        let created = Core::request(Request::CreateProject { name: self.name(cx), folders }, cx);
        self.creating = true;
        self.error = None;
        cx.spawn_in(window, async move |this, cx| {
            let created = created.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                match created {
                    Ok(reply) => {
                        window.close_dialog(cx);
                        if let Reply::Project(project) = reply {
                            Workspace::defer(window, cx, move |w, _, cx| w.choose_project(project.id, cx));
                        }
                    }
                    Err(e) => this.error = Some(format!("{e:#}").into()),
                }
                cx.notify();
                window.refresh();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_folder(&self, ix: usize, path: &std::path::Path, cx: &mut Context<Self>) -> impl IntoElement {
        let name = model::folder_name(path);
        let muted = cx.theme().muted_foreground;
        let last = ix + 1 == self.folders.len();
        let button = |id: &'static str, icon: IconName, label: String| {
            Button::new((id, ix)).ghost().xsmall().icon(icon).tooltip(label)
        };
        h_flex()
            .id(SharedString::from(path.display().to_string()))
            .gap_2()
            .px_3()
            .py_2()
            .when(ix > 0, |row| row.border_t_1().border_color(cx.theme().border))
            .child(Icon::new(IconName::Folder).small().text_color(muted).flex_shrink_0())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().child(name.clone()))
                    .child(div().truncate().text_xs().text_color(muted).child(model::short_path(path))),
            )
            .when(ix == 0, |row| {
                row.child(div().flex_shrink_0().text_xs().text_color(muted).child("Primary"))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(
                        button("up", IconName::ChevronUp, format!("Move {name} up"))
                            .disabled(ix == 0)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.folders.swap(ix, ix - 1);
                                this.folders_changed(window, cx);
                            })),
                    )
                    .child(
                        button("down", IconName::ChevronDown, format!("Move {name} down"))
                            .disabled(last)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.folders.swap(ix, ix + 1);
                                this.folders_changed(window, cx);
                            })),
                    )
                    .child(button("remove", IconName::Close, format!("Remove {name}")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.folders.remove(ix);
                            this.folders_changed(window, cx);
                        }),
                    )),
            )
    }
}

impl Render for ProjectForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folders = self.folders.clone();
        let rows: Vec<_> = folders
            .iter()
            .enumerate()
            .map(|(ix, path)| self.render_folder(ix, path, cx).into_any_element())
            .collect();
        let theme = cx.theme();
        let label = |text: &'static str| div().text_sm().font_weight(FontWeight::MEDIUM).child(text);
        let highlight = theme.drag_border;
        v_flex()
            .id("project-form")
            .pt_2()
            .gap_4()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.add(paths.paths().to_vec(), window, cx);
            }))
            .child(
                v_flex()
                    .gap_2()
                    .child(label("Name"))
                    .child(Input::new(&self.name).id("project-name").aria_label("Name")),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex().justify_between().child(label("Folders")).child(
                            Button::new("add-folders")
                                .small()
                                .label("Add folders…")
                                .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                        ),
                    )
                    .child(
                        v_flex()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(highlight))
                            .children(rows)
                            .when(folders.is_empty(), |list| {
                                list.child(
                                    h_flex()
                                        .justify_center()
                                        .py_6()
                                        .text_sm()
                                        .text_color(theme.muted_foreground)
                                        .child("Drop folders here"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("New sessions start in the primary folder unless you choose another."),
                    ),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .id("project-error")
                    .test_support()
                    .aria_label(error.clone())
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
            }))
    }
}
