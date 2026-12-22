//! Commands: their shortcuts, the application menu and the context menus.

use bc_proto::{
    Agent, AgentChoice, AgentId, Folder, FolderId, NewFolder, ProjectId, Request, SessionId, SessionKind,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use crate::appearance::{self, Choice};
use crate::core::Core;
use crate::dialogs;
use crate::settings_panel::Page;
use crate::state_icon::kind_icon;
use crate::workspace::Workspace;

actions!(
    better_code,
    [
        About,
        ClosePanel,
        CloseWindow,
        CommandPalette,
        Hide,
        HideOthers,
        Minimize,
        NewClaudeSession,
        NewProject,
        NewShell,
        NextTab,
        OpenSettings,
        PreviousTab,
        Quit,
        QuitAndStop,
        ShowAll,
        ShowInbox,
        SplitDown,
        SplitRight,
        ToggleSidebar,
        UseDarkAppearance,
        UseLightAppearance,
        UseSystemAppearance,
        Zoom,
    ]
);

/// Shows a tab of the current group, counting from 0.
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = better_code, no_json)]
pub struct SelectTab(pub usize);

pub fn init(cx: &mut App) {
    // Without a context, so that they work wherever the focus is.
    cx.bind_keys([
        KeyBinding::new("cmd-t", NewClaudeSession, None),
        KeyBinding::new("cmd-shift-t", NewShell, None),
        KeyBinding::new("cmd-w", ClosePanel, None),
        // How the platform reports cmd-shift-[ depends on the keyboard.
        KeyBinding::new("cmd-{", PreviousTab, None),
        KeyBinding::new("cmd-}", NextTab, None),
        KeyBinding::new("cmd-shift-[", PreviousTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        KeyBinding::new("cmd-k", CommandPalette, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-i", ShowInbox, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    let digits = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9"];
    cx.bind_keys(digits.into_iter().enumerate().map(|(ix, key)| KeyBinding::new(key, SelectTab(ix), None)));

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    Workspace::on_action(cx, |w, _: &NewClaudeSession, window, cx| {
        w.new_session(SessionKind::Claude, window, cx)
    });
    Workspace::on_action(cx, |w, _: &NewShell, window, cx| w.new_session(SessionKind::Shell, window, cx));
    Workspace::on_action(cx, |w, _: &ClosePanel, window, cx| w.close_current(window, cx));
    Workspace::on_action(cx, |w, _: &NextTab, window, cx| w.step_tab(1, window, cx));
    Workspace::on_action(cx, |w, _: &PreviousTab, window, cx| w.step_tab(-1, window, cx));
    Workspace::on_action(cx, |w, tab: &SelectTab, window, cx| w.select_tab(tab.0, window, cx));
    Workspace::on_action(cx, |w, _: &SplitRight, window, cx| {
        w.split(gpui_kit::component::Placement::Right, window, cx)
    });
    Workspace::on_action(cx, |w, _: &SplitDown, window, cx| {
        w.split(gpui_kit::component::Placement::Bottom, window, cx)
    });
    Workspace::on_action(cx, |w, _: &ShowInbox, window, cx| w.show_inbox(window, cx));
    Workspace::on_action(cx, |w, _: &OpenSettings, window, cx| w.show_settings(Page::General, window, cx));
    Workspace::on_action(cx, |w, _: &ToggleSidebar, _, cx| w.toggle_sidebar(cx));
    Workspace::on_action(cx, |_, _: &CommandPalette, window, cx| crate::palette::open_commands(window, cx));
    Workspace::on_action(cx, |_, _: &NewProject, window, cx| crate::project_dialog::open(vec![], window, cx));
    Workspace::on_action(cx, |_, _: &About, window, cx| dialogs::about(window, cx));
    Workspace::on_action(cx, |_, _: &QuitAndStop, window, cx| dialogs::quit_and_stop(window, cx));
    Workspace::on_action(cx, |_, _: &Minimize, window, _| window.minimize_window());
    Workspace::on_action(cx, |_, _: &Zoom, window, _| window.zoom_window());
    Workspace::on_action(cx, |_, _: &CloseWindow, window, _| window.remove_window());
    cx.on_action(|_: &UseSystemAppearance, cx| appearance::choose(Choice::System, cx));
    cx.on_action(|_: &UseLightAppearance, cx| appearance::choose(Choice::Light, cx));
    cx.on_action(|_: &UseDarkAppearance, cx| appearance::choose(Choice::Dark, cx));

    // Only what macOS expects there: everything else is in the window. After
    // the keys, which the menus read once.
    cx.set_menus([
        Menu::new("better-code").items([
            MenuItem::action("About better-code", About),
            MenuItem::separator(),
            MenuItem::action("Settings", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Hide better-code", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit better-code", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
    ]);
}

/// What a command is called, and what runs it.
pub type Command = (&'static str, Box<dyn Action>);

/// The commands that have keys, by what they are about.
pub fn shortcuts() -> Vec<(&'static str, Vec<Command>)> {
    vec![
        (
            "Sessions",
            vec![
                ("New Claude session", Box::new(NewClaudeSession)),
                ("New shell", Box::new(NewShell)),
                ("New shell on the right", Box::new(SplitRight)),
                ("New shell below", Box::new(SplitDown)),
            ],
        ),
        (
            "Tabs",
            vec![
                ("Next tab", Box::new(NextTab)),
                ("Previous tab", Box::new(PreviousTab)),
                ("Close tab", Box::new(ClosePanel)),
            ],
        ),
        (
            "Window",
            vec![
                ("Command palette", Box::new(CommandPalette)),
                ("Inbox", Box::new(ShowInbox)),
                ("Toggle sidebar", Box::new(ToggleSidebar)),
                ("Settings", Box::new(OpenSettings)),
            ],
        ),
    ]
}

/// What can be created, for the button of the title bar.
pub fn new_menu(menu: PopupMenu) -> PopupMenu {
    let add = |menu: PopupMenu, icon, label: &'static str, action: Box<dyn Action>| {
        menu.menu_with_icon(label, icon, action)
    };
    let menu = add(menu, IconName::Bot, "New Claude session", Box::new(NewClaudeSession));
    let menu = add(menu, IconName::SquareTerminal, "New shell", Box::new(NewShell)).separator();
    let menu = add(menu, IconName::PanelRight, "New shell on the right", Box::new(SplitRight));
    let menu = add(menu, IconName::PanelBottom, "New shell below", Box::new(SplitDown)).separator();
    add(menu, IconName::FolderPlus, "New project…", Box::new(NewProject))
}

fn item(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, window, cx| run(window, cx))
}

/// An item that sends a request.
fn request(label: impl Into<SharedString>, request: Request) -> PopupMenuItem {
    item(label, move |window, cx| Core::send(request.clone(), window, cx))
}

pub fn session_menu(menu: PopupMenu, id: &SessionId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let Some(session) = core.read(cx).snapshot.session(id) else { return menu };
    let (id, name) = (id.clone(), crate::model::label(session));
    let menu = menu.item(item("Rename…", {
        let (id, name) = (id.clone(), session.name.clone().unwrap_or_default());
        move |window, cx| {
            let id = id.clone();
            dialogs::rename("Rename session", &name, true, window, cx, move |name| Request::RenameSession {
                session: id.clone(),
                name: Some(name).filter(|n| !n.is_empty()),
            })
        }
    }));
    if session.running() {
        let kill = item("Stop…", move |window, cx| {
            dialogs::confirm(
                format!("Stop “{name}”?"),
                "Its process ends now. The session stays in the list and can be started again.",
                "Stop",
                Request::Kill { session: id.clone() },
                window,
                cx,
            )
        });
        return menu.separator().item(kill.danger());
    }
    let resume = match session.kind {
        SessionKind::Claude => "Resume",
        SessionKind::Shell => "Run again",
    };
    let resume = item(resume, {
        let id = id.clone();
        move |window, cx| {
            let id = id.clone();
            Workspace::defer(window, cx, move |w, window, cx| w.resume(&id, window, cx))
        }
    });
    let remove = match session.kind {
        SessionKind::Shell => request("Remove", Request::RemoveSession { session: id }),
        SessionKind::Claude => item("Remove…", move |window, cx| {
            dialogs::confirm(
                format!("Remove “{name}”?"),
                "It can not be resumed from better-code after this.",
                "Remove",
                Request::RemoveSession { session: id.clone() },
                window,
                cx,
            )
        }),
    };
    menu.item(resume).separator().item(remove.danger())
}

/// The sessions that can be started in a project: one item for each kind or,
/// with several folders, for each kind and folder.
/// Who can take over the work of an agent.
pub fn hand_over_menu(
    menu: PopupMenu,
    id: &AgentId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let backends = Core::global(cx).read(cx).backends.clone();
    if backends.is_empty() {
        return menu.label("No other agents are set up");
    }
    let to = |id: &AgentId, label: &str, backend: &str, model: Option<String>| {
        let choice = AgentChoice { backend: Some(backend.into()), model, effort: None };
        request(label.to_owned(), Request::SwitchAgent { agent: id.clone(), choice })
    };
    backends.into_iter().fold(menu, |menu, backend| {
        if backend.models.is_empty() {
            return menu.item(to(id, &backend.name, &backend.name, None));
        }
        let id = id.clone();
        menu.submenu(backend.name.clone(), window, cx, move |menu, _, _| {
            let default = match &backend.default_model {
                Some(model) => format!("Default ({model})"),
                None => "Default".into(),
            };
            let menu = menu.item(to(&id, &default, &backend.name, None)).separator();
            backend
                .models
                .iter()
                .fold(menu, |menu, model| menu.item(to(&id, model, &backend.name, Some(model.clone()))))
        })
    })
}

pub fn open_agent_item(agent: &Agent) -> PopupMenuItem {
    let id = agent.id.clone();
    let label =
        format!("{}: {} ({})", agent.role, agent.title, crate::model::agent_state(agent).to_lowercase());
    item(label, move |window, cx| {
        let id = id.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_agent(&id, window, cx));
    })
}

pub fn agent_menu(
    menu: PopupMenu,
    id: &AgentId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(agent) = Core::global(cx).read(cx).snapshot.agent(id).cloned() else { return menu };
    let end = end_agent_item(&agent);
    if !agent.active() {
        return menu.item(end);
    }
    let to = id.clone();
    menu.submenu("Hand over to", window, cx, move |menu, window, cx| hand_over_menu(menu, &to, window, cx))
        .separator()
        .item(end)
}

/// Stops it, or forgets it if its work is over.
pub fn end_agent_item(agent: &Agent) -> PopupMenuItem {
    let id = agent.id.clone();
    match agent.active() {
        true => request("Stop", Request::StopAgent { agent: id }).danger(),
        false => request("Remove", Request::RemoveAgent { agent: id }),
    }
}

pub fn new_session_menu(menu: PopupMenu, project: ProjectId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let Some(project) = core.read(cx).snapshot.project(project) else { return menu };
    let start = |label: String, kind: SessionKind, folder: FolderId| {
        item(label, move |window, cx| {
            Workspace::defer(window, cx, move |w, window, cx| w.start(kind, folder, None, window, cx))
        })
        .icon(kind_icon(kind))
    };
    let kinds = [(SessionKind::Claude, "New Claude session"), (SessionKind::Shell, "New shell")];
    if let [folder] = project.folders.as_slice() {
        return kinds
            .iter()
            .fold(menu, |menu, (kind, label)| menu.item(start(label.to_string(), *kind, folder.id)));
    }
    kinds.iter().fold(menu, |menu, (kind, label)| {
        let menu = menu.label(format!("{label} in"));
        project.folders.iter().fold(menu, |menu, f| menu.item(start(f.alias.clone(), *kind, f.id)))
    })
}

pub fn project_menu(
    menu: PopupMenu,
    id: ProjectId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let core = Core::global(cx);
    let Some(project) = core.read(cx).snapshot.project(id).cloned() else { return menu };
    let mut menu = new_session_menu(menu, id, cx).separator().label("Folders");
    let only = project.folders.len() == 1;
    for folder in project.folders {
        let label = if folder.primary { format!("{} (primary)", folder.alias) } else { folder.alias.clone() };
        let icon = component::Icon::new(component::IconName::Folder);
        menu = menu.submenu_with_icon(Some(icon), label, window, cx, move |menu, _, _| {
            folder_menu(menu, &folder, only)
        });
    }
    let (rename, delete) = (project.name.clone(), project.name);
    menu.item(item("Add folders…", move |window, cx| add_folders(id, window, cx)))
        .separator()
        .item(item("Rename project…", move |window, cx| rename_project(id, &rename, window, cx)))
        .item(item("Delete project…", move |window, cx| delete_project(id, &delete, window, cx)).danger())
}

pub fn folder_menu(menu: PopupMenu, folder: &Folder, only: bool) -> PopupMenu {
    let (id, alias, path) = (folder.id, folder.alias.clone(), folder.path.clone());
    let primary = Request::UpdateFolder { folder: id, alias: None, primary: true };
    menu.item(request("Make primary", primary).disabled(folder.primary))
        .item(item("Rename…", move |window, cx| {
            dialogs::rename("Rename folder", &alias, false, window, cx, move |name| Request::UpdateFolder {
                folder: id,
                alias: Some(name),
                primary: false,
            })
        }))
        .item(item("Show in Finder", move |_, cx| cx.reveal_path(&path)))
        .separator()
        .item(request("Remove from project", Request::RemoveFolder { folder: id }).disabled(only).danger())
}

pub fn rename_project(id: ProjectId, name: &str, window: &mut Window, cx: &mut App) {
    dialogs::rename("Rename project", name, false, window, cx, move |name| Request::RenameProject {
        project: id,
        name,
    });
}

pub fn delete_project(id: ProjectId, name: &str, window: &mut Window, cx: &mut App) {
    dialogs::confirm(
        format!("Delete “{name}”?"),
        "Its sessions leave the list. The folders on disk are not touched.",
        "Delete",
        Request::DeleteProject { project: id },
        window,
        cx,
    );
}

pub fn pick_folders(cx: &App) -> impl Future<Output = Result<Vec<std::path::PathBuf>>> + use<> {
    let options =
        PathPromptOptions { files: false, directories: true, multiple: true, prompt: Some("Add".into()) };
    let picked = cx.prompt_for_paths(options);
    // A dropped channel is a picker that was closed.
    async move { picked.await.unwrap_or(Ok(None)).map(Option::unwrap_or_default) }
}

pub fn add_folders(project: ProjectId, window: &mut Window, cx: &mut App) {
    let picked = pick_folders(cx);
    window
        .spawn(cx, async move |cx| {
            let picked = picked.await;
            let _ = cx.update(|window, cx| match picked {
                Ok(paths) => {
                    for path in paths {
                        let folder = NewFolder { path, alias: None };
                        Core::send(Request::AddFolder { project, folder }, window, cx);
                    }
                }
                Err(e) => crate::core::show_error(&e, window, cx),
            });
        })
        .detach();
}
