//! What can be changed about the app, in a tab.

use std::collections::HashMap;

use bc_proto::{Folder, Project, ProjectId};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::setting::{
    SelectIndex, SettingField, SettingGroup, SettingItem, SettingPage, SettingSection, Settings,
    SettingsState,
};
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::appearance::{self, Choice};
use crate::core::Core;
use crate::menus::{self, CommandPalette, NewProject, QuitAndStop};
use crate::model;
use crate::workflow_form::{self, ChecksForm};

mod backends;
mod config;
mod prompts;
mod telegram;
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "settings";

/// In the order of the pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Memory,
    Telegram,
    Backends,
    Prompts,
    Projects,
    Shortcuts,
    About,
}

/// How many there are before the ones of the workflow of each project.
const PAGES: usize = Page::About as usize + 1;

pub struct SettingsPanel {
    core: Entity<Core>,
    state: Entity<SettingsState>,
    /// The checks of each project, which may be being edited.
    checks: HashMap<ProjectId, Entity<ChecksForm>>,
    /// The prompts, with the text that is not saved yet.
    prompts: Entity<prompts::PromptsForm>,
    /// The backends, with the one that is being set up.
    backends: Entity<backends::BackendsForm>,
    /// The remote control, with the token that is being typed.
    telegram: Entity<telegram::TelegramForm>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let state = cx.new(|cx| SettingsState::new(window, cx));
        let mut subscriptions = vec![
            cx.observe(&core, |_, _, cx| cx.notify()),
            cx.on_focus_in(&state.focus_handle(cx), window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        #[cfg(unix)]
        if let Some(command) = crate::command_line::entity(cx) {
            subscriptions.push(cx.observe(&command, |_, _, cx| cx.notify()));
        }
        let prompts = cx.new(prompts::PromptsForm::new);
        let backends = cx.new(backends::BackendsForm::new);
        let telegram = cx.new(|cx| telegram::TelegramForm::new(window, cx));
        Self {
            core,
            state,
            checks: HashMap::new(),
            prompts,
            backends,
            telegram,
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.show_index(page as usize, cx);
    }

    pub fn show_workflow(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        let place = self.core.read(cx).snapshot.projects.iter().position(|p| p.id == project);
        if let Some(ix) = place {
            self.show_index(PAGES + ix, cx);
        }
    }

    fn show_index(&self, page_ix: usize, cx: &mut Context<Self>) {
        let index = SelectIndex { page_ix, group_ix: None };
        self.state.update(cx, |state, cx| state.set_selected_index(index, cx));
    }
}

/// A row with controls on its right.
pub fn row<E: IntoElement + 'static>(
    title: impl Into<SharedString>,
    render: impl Fn(&mut Window, &mut App) -> E + 'static,
) -> SettingItem {
    SettingItem::new(title, SettingField::render(move |_, window, cx| render(window, cx)))
}

fn general(settings: &bc_proto::Settings, cx: &App) -> SettingPage {
    let theme = row("Theme", |_, cx| {
        let chosen = appearance::choice(cx);
        let choices = [
            (Choice::System, "theme-system", "System", IconName::Monitor),
            (Choice::Light, "theme-light", "Light", IconName::Sun),
            (Choice::Dark, "theme-dark", "Dark", IconName::Moon),
        ];
        ButtonGroup::new("theme").outline().small().children(choices.map(|(choice, id, label, icon)| {
            Button::new(id)
                .icon(icon)
                .label(label)
                .selected(choice == chosen)
                .on_click(move |_, _, cx| appearance::choose(choice, cx))
        }))
    });
    let appearance = SettingGroup::new()
        .title("Appearance")
        .item(theme.description("Terminals and the Claude sessions in them change too."));
    let mut groups = vec![appearance];
    #[cfg(unix)]
    groups.push(crate::command_line::settings_group(cx));
    groups.extend(config::general(settings));
    groups.push(data_group());
    SettingPage::new("General").icon(IconName::Palette).groups(groups)
}

/// Where the data is, and what is said about it.
fn data_group() -> SettingGroup {
    #[cfg(feature = "driver")]
    let folder = match std::env::var_os("BC_DEMO") {
        Some(_) => "/Users/demo/.bc".to_owned(),
        None => bc_proto::home().display().to_string(),
    };
    #[cfg(not(feature = "driver"))]
    let folder = bc_proto::home().display().to_string();
    let mut items = vec![row("Folder", |_, _| div()).description(folder)];
    if let Some(notice) = bc_proto::home_notice() {
        items.push(row("Notice", |_, _| div()).description(notice));
    }
    SettingGroup::new().title("Data").items(items)
}

fn project(project: &Project) -> SettingGroup {
    let only = project.folders.len() == 1;
    let folder = |folder: &Folder| {
        let (folder, path) = (folder.clone(), model::short_path(&folder.path));
        row(folder.alias.clone(), move |_, cx| {
            let menu = folder.clone();
            h_flex()
                .gap_2()
                .when(folder.primary, |row| {
                    row.child(div().text_xs().text_color(cx.theme().muted_foreground).child("Primary"))
                })
                .child(
                    Button::new(("folder", folder.id as u64))
                        .ghost()
                        .small()
                        .icon(IconName::Ellipsis)
                        .tooltip("Folder options")
                        .dropdown_menu(move |m, _, _| menus::folder_menu(m, &menu, only)),
                )
        })
        .description(path)
    };
    let (id, name) = (project.id, project.name.clone());
    let button = move |name: &str, label: &'static str| {
        Button::new(SharedString::from(format!("{name}-{id}"))).small().label(label)
    };
    let buttons = move || {
        let (rename, delete) = (name.clone(), name.clone());
        h_flex()
            .gap_2()
            .child(
                button("add-folders", "Add folders…")
                    .on_click(move |_, window, cx| menus::add_folders(id, window, cx)),
            )
            .child(
                button("rename-project", "Rename…")
                    .on_click(move |_, window, cx| menus::rename_project(id, &rename, window, cx)),
            )
            .child(div().flex_1())
            .child(
                button("delete-project", "Delete…")
                    .ghost()
                    .on_click(move |_, window, cx| menus::delete_project(id, &delete, window, cx)),
            )
    };
    let workflow = row("Workflow", move |_, _| {
        Button::new(("workflow", id as u64)).small().label("Change…").on_click(move |_, window, cx| {
            Workspace::defer(window, cx, move |w, window, cx| w.show_workflow(id, window, cx));
        })
    });
    SettingGroup::new()
        .title(project.name.clone())
        .items(project.folders.iter().map(folder))
        .item(workflow.description(model::checks::summary(&project.config)))
        .footer(move |_, _| buttons())
}

fn projects(all: &[Project]) -> SettingPage {
    let new = || {
        Button::new("settings-new-project")
            .small()
            .icon(IconName::FolderPlus)
            .label("New project…")
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewProject), cx))
    };
    let page = SettingPage::new("Projects").icon(IconName::Folder);
    if all.is_empty() {
        let none = row("No projects yet", move |_, _| new());
        return page.group(
            SettingGroup::new()
                .item(none.description("A project is one or more folders that you work on together.")),
        );
    }
    page.title_suffix(move |_, _| new()).groups(all.iter().map(project))
}

/// The backends: the ones there are, and the form to set up another.
fn backends_page(form: Entity<backends::BackendsForm>) -> SettingPage {
    let item = row("Programs that run agents", move |_, _| form.clone())
        .layout(gpui_kit::Axis::Vertical)
        .description("Values of the environment are hidden once saved.");
    SettingPage::new("Backends").icon(IconName::SquareTerminal).group(SettingGroup::new().item(item))
}

/// The prompts: one editor, which keeps what is typed while the page is open.
fn prompts_page(form: Entity<prompts::PromptsForm>) -> SettingPage {
    let item = SettingItem::render(move |_, _, _| fill_page(form.clone())).keywords([
        "prompts",
        "what agents are told",
        "default",
    ]);
    SettingPage::new("Prompts")
        .icon(IconName::MessageCircle)
        .description("What agents are told. Your text replaces the default, which you can get back.")
        .group(SettingGroup::new().variant(GroupBoxVariant::Normal).item(item))
}

/// A view as tall as what is in sight of its page, so that the page does not
/// scroll, except in a window that is too short for the view. A page gives its items all the height they ask for, so the view is
/// laid out once the place of the page is known.
fn fill_page<V: Render>(view: Entity<V>) -> impl IntoElement {
    let least = rems(18.);
    canvas(
        move |place, window, cx| {
            let page = window.content_mask().bounds;
            // The margins of the page are the same on every side.
            let margin = place.left() - page.left();
            let height = (page.size.height - margin * 2.).max(least.to_pixels(window.rem_size()));
            let mut view = view.into_any_element();
            view.prepaint_as_root(place.origin, size(place.size.width, height).into(), window, cx);
            view
        },
        |_, mut view, window, cx| view.paint(window, cx),
    )
    .w_full()
    .h(least)
}

fn shortcuts() -> SettingPage {
    let groups = menus::shortcuts().into_iter().map(|(title, actions)| {
        let items = actions.into_iter().map(|(label, action)| {
            row(label, move |window, _| {
                h_flex().children(Kbd::global_binding_for_action(action.as_ref(), window).map(Kbd::outline))
            })
        });
        SettingGroup::new().title(title).items(items)
    });
    SettingPage::new("Shortcuts").icon(IconName::Keyboard).groups(groups)
}

fn about(running: Option<String>) -> SettingPage {
    let version = row("Version", |_, _| env!("CARGO_PKG_VERSION"));
    let stop = row("Stop everything", |_, _| {
        Button::new("settings-stop")
            .small()
            .label("Quit and stop everything…")
            .on_click(|_, window, cx| window.dispatch_action(Box::new(QuitAndStop), cx))
    });
    let sessions = match running {
        None => "Nothing is running.".to_owned(),
        Some(running) => format!("Running: {running}. Closing the window does not stop them."),
    };
    SettingPage::new("About")
        .icon(IconName::Info)
        .group(SettingGroup::new().item(version).item(stop.description(sessions)))
}

impl BasePanel for SettingsPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }
}

impl Panel for SettingsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .text_sm()
            .child(Icon::new(IconName::Settings).small().text_color(cx.theme().muted_foreground))
            .child("Settings")
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for SettingsPanel {}

impl Focusable for SettingsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ids: Vec<_> = self.core.read(cx).snapshot.projects.iter().map(|p| p.id).collect();
        self.checks.retain(|id, _| ids.contains(id));
        for id in ids {
            self.checks.entry(id).or_insert_with(|| cx.new(|cx| ChecksForm::new(id, cx)));
        }
        let core = self.core.read(cx);
        let snapshot = &core.snapshot;
        let running = model::running(snapshot);
        // In the order of `Page`.
        let memory = config::memory(&snapshot.settings, &core.backends);
        let telegram = telegram::page(self.telegram.clone());
        let prompts = prompts_page(self.prompts.clone());
        let backends = backends_page(self.backends.clone());
        let pages = [
            general(&snapshot.settings, cx),
            memory,
            telegram,
            backends,
            prompts,
            projects(&snapshot.projects),
            shortcuts(),
            about(running),
        ];
        let workflows: Vec<_> = snapshot
            .projects
            .iter()
            .filter_map(|p| Some(workflow_form::page(p, core.config(p.id)?, self.checks.get(&p.id)?.clone())))
            .collect();
        let settings = Settings::new("settings")
            .state(&self.state)
            .sidebar_width(px(200.))
            .pages(pages.map(|page| page.resettable(false)));
        let settings = match workflows.is_empty() {
            true => settings,
            false => settings.section(
                SettingSection::new("Workflow")
                    .pages(workflows.into_iter().map(|page| page.resettable(false))),
            ),
        };
        div().size_full().bg(cx.theme().background).child(settings)
    }
}

/// The options of the app that are not in sight, for the button at the end of
/// the sidebar.
pub fn more_menu(menu: component::menu::PopupMenu) -> component::menu::PopupMenu {
    let page = |label: &'static str, page: Page| {
        component::menu::PopupMenuItem::new(label).on_click(move |_, window, cx| {
            Workspace::defer(window, cx, move |w, window, cx| w.show_settings(page, window, cx));
        })
    };
    menu.menu("Command palette…", Box::new(CommandPalette))
        .item(page("Manage projects", Page::Projects))
        .item(page("Telegram remote control", Page::Telegram))
        .item(page("Keyboard shortcuts", Page::Shortcuts))
        .item(page("About better-code", Page::About))
        .separator()
        .menu("Quit", Box::new(menus::Quit))
        .menu("Quit and stop everything…", Box::new(QuitAndStop))
}
