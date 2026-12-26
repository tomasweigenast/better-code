//! Commands: their shortcuts, the application menu and the context menus.

use bc_proto::{
    Agent, AgentChoice, AgentId, Executor, FlowId, FlowStart, Folder, FolderId, NewFolder, Origin, PlanId,
    PlanRef, PlanStatus, ProjectId, Request, SessionId, SessionKind, Stage, StageKind, StageSwitch, TaskId,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::appearance::{self, Choice};
use crate::core::Core;
use crate::dialogs;
use crate::editor::menus as open_in;
use crate::model;
use crate::settings_panel::Page;
use crate::state_icon::kind_icon;
use crate::tasks_panel::TasksPanel;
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
        MoveTaskDown,
        MoveTaskUp,
        NewClaudeSession,
        NewProject,
        NewShell,
        NextTab,
        OpenSettings,
        InstallCommand,
        UninstallCommand,
        PreviousTab,
        Quit,
        QuitAndStop,
        RemoveTask,
        ShowAll,
        ShowInbox,
        ShowMemory,
        ShowTasks,
        ShowUsage,
        OpenMemorySettings,
        OpenBackendsSettings,
        OpenInEditor,
        OpenPromptsSettings,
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

/// Where the keys of a task work: while it has the focus.
pub const TASK_CONTEXT: &str = "Task";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-up", MoveTaskUp, Some(TASK_CONTEXT)),
        KeyBinding::new("alt-down", MoveTaskDown, Some(TASK_CONTEXT)),
        KeyBinding::new("backspace", RemoveTask, Some(TASK_CONTEXT)),
        KeyBinding::new("delete", RemoveTask, Some(TASK_CONTEXT)),
    ]);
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
        KeyBinding::new("cmd-j", ShowTasks, None),
        KeyBinding::new("cmd-shift-m", ShowMemory, None),
        KeyBinding::new("cmd-u", ShowUsage, None),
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
    Workspace::on_action(cx, |w, _: &ShowTasks, window, cx| w.show_current_tasks(window, cx));
    Workspace::on_action(cx, |w, _: &ShowMemory, window, cx| w.show_current_memory(window, cx));
    Workspace::on_action(cx, |w, _: &ShowUsage, window, cx| w.show_usage(window, cx));
    Workspace::on_action(cx, |w, _: &OpenSettings, window, cx| w.show_settings(Page::General, window, cx));
    Workspace::on_action(cx, |_, _: &InstallCommand, window, cx| change_command(true, window, cx));
    Workspace::on_action(cx, |_, _: &UninstallCommand, window, cx| change_command(false, window, cx));
    Workspace::on_action(cx, |w, _: &OpenBackendsSettings, window, cx| {
        w.show_settings(Page::Backends, window, cx)
    });
    Workspace::on_action(cx, |w, _: &OpenPromptsSettings, window, cx| {
        w.show_settings(Page::Prompts, window, cx)
    });
    Workspace::on_action(cx, |w, _: &OpenMemorySettings, window, cx| {
        w.show_settings(Page::Memory, window, cx)
    });
    Workspace::on_action(cx, |w, _: &ToggleSidebar, _, cx| w.toggle_sidebar(cx));
    Workspace::on_action(cx, |_, _: &CommandPalette, window, cx| crate::palette::open_commands(window, cx));
    Workspace::on_action(cx, |w, _: &OpenInEditor, window, cx| w.open_current_in_editor(window, cx));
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
            MenuItem::action("Install 'bcode' in Terminal…", InstallCommand),
            MenuItem::action("Uninstall 'bcode' from Terminal…", UninstallCommand),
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
                ("Tasks of the project", Box::new(ShowTasks)),
                ("Memory of the project", Box::new(ShowMemory)),
                ("Usage", Box::new(ShowUsage)),
                ("Toggle sidebar", Box::new(ToggleSidebar)),
                ("Settings", Box::new(OpenSettings)),
            ],
        ),
    ]
}

/// The `bcode` command is a link to the app: there is none where it cannot be made.
fn change_command(install: bool, window: &mut Window, cx: &mut App) {
    #[cfg(unix)]
    crate::command_line::change(install, window, cx);
    #[cfg(not(unix))]
    {
        let note = gpui_kit::component::notification::Notification::error(
            "The bcode command is not available on this system",
        );
        gpui_kit::component::WindowExt::push_notification(window, note, cx);
    }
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
    let (id, name) = (id.clone(), model::label(session));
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
    let menu = open_in::items(menu, &open_in::session_dir(session));
    if session.running() {
        let menu = session_work(menu, &id, cx);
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
    menu.separator().item(resume).separator().item(remove.danger())
}

/// What a session of Claude can start, or stop, of the workflow.
fn session_work(menu: PopupMenu, id: &SessionId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let snapshot = &core.read(cx).snapshot;
    let Some(session) = snapshot.session(id).filter(|s| s.kind == SessionKind::Claude) else { return menu };
    if let Some(flow) = snapshot.session_flow(id) {
        return flow_menu(menu.separator(), &flow.id, cx);
    }
    let free = model::flow::is_free(snapshot, session);
    let next = model::flow::next_task(snapshot, session).is_some();
    let start = |label: &'static str, start| {
        request(label, Request::StartFlow { session: id.clone(), start }).disabled(!free)
    };
    menu.separator()
        .item(start("Take the next task", FlowStart::Next).disabled(!free || !next))
        .item(start("Run checks", FlowStart::Checks))
}

/// What can be done with the work of a session on a task, or with a stage.
pub fn flow_menu(menu: PopupMenu, id: &FlowId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let Some(flow) = core.read(cx).snapshot.flow(id) else { return menu };
    let targets = open_in::review(&core.read(cx).snapshot, flow);
    let menu = open_in::items(menu, &targets);
    let menu = if targets.is_empty() { menu } else { menu.separator() };
    let (id, title) = (id.clone(), model::flow::title(flow));
    let review = item("Review its changes", {
        let id = id.clone();
        move |window, cx| {
            let id = id.clone();
            Workspace::defer(window, cx, move |w, window, cx| w.open_review(&id, window, cx));
        }
    });
    let approval = flow.stage == Stage::Approval;
    if let Some(of) = flow.plan.clone() {
        let menu = menu.when(approval, |menu| menu.item(review));
        return match of.stage {
            Some(stage) => menu.item(cancel_stage_item(&of.plan, &stage, cx)),
            None => menu.item(cancel_plan_item(&of.plan, cx)),
        };
    }
    let stop = item("Stop following…", move |window, cx| {
        dialogs::confirm(
            format!("Stop following “{title}”?"),
            "The session and its changes stay as they are, but nobody checks or commits them.",
            "Stop following",
            Request::StopFlow { flow: id.clone() },
            window,
            cx,
        )
    });
    menu.when(approval, |menu| menu.item(review)).item(stop.danger())
}

fn cancel_stage_item(plan: &PlanId, stage: &str, cx: &App) -> PopupMenuItem {
    let core = Core::global(cx);
    let title = core.read(cx).snapshot.plan(plan).map(|plan| model::plan::title(plan, stage).to_owned());
    let (title, plan, stage) = (title.unwrap_or_default(), plan.clone(), stage.to_owned());
    item("Stop stage…", move |window, cx| {
        dialogs::confirm(
            format!("Stop “{title}”?"),
            "Its agents and its session end now, and the stages that depend on it wait. Its files stay, \
             and you can try it again.",
            "Stop",
            Request::CancelPlan { origin: Origin::default(), plan: plan.clone(), stage: Some(stage.clone()) },
            window,
            cx,
        )
    })
    .danger()
}

fn cancel_plan_item(plan: &PlanId, cx: &App) -> PopupMenuItem {
    let core = Core::global(cx);
    let title = core.read(cx).snapshot.plan(plan).map(|plan| plan.label().to_owned());
    let (title, plan) = (title.unwrap_or_default(), plan.clone());
    item("Stop plan…", move |window, cx| {
        dialogs::confirm(
            format!("Stop “{title}”?"),
            "Everything that runs for it ends now. What is done and the files stay, and it can go on later.",
            "Stop",
            Request::CancelPlan { origin: Origin::default(), plan: plan.clone(), stage: None },
            window,
            cx,
        )
    })
    .danger()
}

pub fn plan_menu(menu: PopupMenu, id: &PlanId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let Some(plan) = core.read(cx).snapshot.plan(id) else { return menu };
    let (origin, id, title) = (Origin::default(), id.clone(), plan.label().to_owned());
    let start = |label| request(label, Request::StartPlan { origin: origin.clone(), plan: id.clone() });
    let menu = match plan.status {
        PlanStatus::Draft => menu.item(start("Start")).separator(),
        PlanStatus::Stopped => menu.item(start("Continue")).separator(),
        PlanStatus::Running | PlanStatus::Closing => return menu.item(cancel_plan_item(&id, cx)),
        PlanStatus::Done => menu,
    };
    let worked = plan.status != PlanStatus::Draft;
    let clean = {
        let (id, title) = (id.clone(), title.clone());
        item("Clean up…", move |window, cx| dialogs::clean_plan(&id, &title, window, cx))
    };
    let remove = item("Remove…", move |window, cx| dialogs::remove_plan(&id, &title, window, cx));
    menu.when(worked, |menu| menu.item(clean)).item(remove.danger())
}

/// Who can do a stage from now on.
pub fn switch_stage_menu(
    menu: PopupMenu,
    work: &PlanRef,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let work = work.clone();
    let to = move |label: &str, executor, backend: &str, model: Option<String>| {
        let agent = AgentChoice { backend: Some(backend.into()), model, effort: None };
        let to = StageSwitch { executor: Some(executor), agent };
        let (origin, plan) = (Origin::default(), work.plan.clone());
        let stage = work.stage.clone().unwrap_or_default();
        request(label.to_owned(), Request::SwitchStage { origin, plan, stage, to })
    };
    let session = to("A session of Claude", Executor::Session, "claude", None);
    let menu = menu.item(session.icon(IconName::Bot)).separator();
    backends_menu(menu, move |label, name, model| to(label, Executor::Headless, name, model), window, cx)
}

/// The menu of a stage where it is not open.
pub fn closed_stage_menu(
    menu: PopupMenu,
    work: &PlanRef,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let to = work.clone();
    let open = item("Open", move |window, cx| {
        let to = to.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_plan(&to, window, cx));
    });
    stage_menu(menu.item(open), work, window, cx)
}

pub fn stage_menu(
    menu: PopupMenu,
    work: &PlanRef,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let core = Core::global(cx);
    let id = work.stage.clone().unwrap_or_default();
    let Some(plan) = core.read(cx).snapshot.plan(&work.plan).cloned() else { return menu };
    let Some((stage, spec)) = plan.stage(&id).zip(plan.spec.stage(&id)) else { return menu };
    let retry =
        Request::RetryPlan { origin: Origin::default(), plan: plan.id.clone(), stage: work.stage.clone() };
    let menu = menu.when(model::plan::is_retryable(stage), |menu| menu.item(request("Try again", retry)));
    let targets = open_in::stage(&plan, &id);
    let menu = open_in::items(if targets.is_empty() { menu } else { menu.separator() }, &targets);
    let menu = if spec.kind == StageKind::Task && model::plan::is_switchable(&plan, stage) {
        let work = work.clone();
        menu.submenu("Hand over to", window, cx, move |menu, window, cx| {
            switch_stage_menu(menu, &work, window, cx)
        })
    } else {
        menu
    };
    menu.when(model::plan::is_stoppable(&plan, stage), |menu| {
        menu.separator().item(cancel_stage_item(&plan.id, &id, cx))
    })
}

/// Who can take a task: any session, or one of the project.
pub fn taker_menu(
    menu: PopupMenu,
    project: ProjectId,
    chosen: Option<SessionId>,
    cx: &App,
    choose: impl Fn(Option<SessionId>, &mut Window, &mut App) + Clone + 'static,
) -> PopupMenu {
    let core = Core::global(cx);
    let option = |label: String, session: Option<SessionId>| {
        let (choose, checked) = (choose.clone(), session == chosen);
        item(label, move |window, cx| choose(session.clone(), window, cx)).checked(checked)
    };
    let menu = menu.item(option("Any session".into(), None));
    let mut sessions = model::flow::takers(&core.read(cx).snapshot, project).peekable();
    let menu = if sessions.peek().is_some() { menu.separator() } else { menu };
    sessions.fold(menu, |menu, s| menu.item(option(model::label(s), Some(s.id.clone()))))
}

/// Where work can start: in the sessions that are free, or in a new one. For
/// the first task of the queue, or for one of them.
pub fn start_menu(menu: PopupMenu, project: ProjectId, task: Option<TaskId>, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let snapshot = &core.read(cx).snapshot;
    let Some(project) = snapshot.project(project) else { return menu };
    let assigned = task.and_then(|id| snapshot.tasks.iter().find(|t| t.id == id)?.session.clone());
    let start = task.map_or(FlowStart::Next, FlowStart::Task);
    let can = |session: &&bc_proto::Session| match (task, &assigned) {
        (None, _) => model::flow::next_task(snapshot, session).is_some(),
        (Some(_), assigned) => assigned.as_ref().is_none_or(|id| *id == session.id),
    };
    let free: Vec<_> = model::flow::takers(snapshot, project.id)
        .filter(|session| model::flow::is_free(snapshot, session))
        .filter(can)
        .collect();
    let menu = match (free.is_empty(), assigned.is_some()) {
        (true, true) => return menu.label("Its session is not free"),
        (true, false) => menu.label("No session is free"),
        (false, _) => menu.label("Start in"),
    };
    let menu = free.into_iter().fold(menu, |menu, session| {
        let request_ = Request::StartFlow { session: session.id.clone(), start: start.clone() };
        menu.item(request(model::label(session), request_).icon(kind_icon(SessionKind::Claude)))
    });
    // One that waits for a session can't start in another.
    let for_new = snapshot.tasks(project.id).any(|t| t.session.is_none());
    if assigned.is_some() || !for_new {
        return menu;
    }
    let only = project.folders.len() == 1;
    project.folders.iter().fold(menu.separator(), |menu, folder| {
        let (start, folder_id) = (start.clone(), folder.id);
        let label = match only {
            true => "A new session".into(),
            false => format!("A new session in {}", folder.alias),
        };
        let run = item(label, move |window, cx| {
            let start = start.clone();
            Workspace::defer(window, cx, move |w, window, cx| w.start_work(folder_id, start, window, cx));
        });
        menu.item(run.icon(IconName::Plus))
    })
}

pub fn task_menu(
    menu: PopupMenu,
    id: TaskId,
    panel: WeakEntity<TasksPanel>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let core = Core::global(cx);
    let snapshot = &core.read(cx).snapshot;
    let Some(task) = snapshot.tasks.iter().find(|t| t.id == id).cloned() else { return menu };
    let queue: Vec<_> = snapshot.tasks(task.project).map(|t| t.id).collect();
    let (at, last) = (queue.iter().position(|t| *t == id).unwrap_or(0), queue.len().saturating_sub(1));
    let to = |label: &'static str, to: usize, off: bool| {
        request(label, Request::MoveTask { task: id, to }).disabled(off)
    };
    let edit = item("Edit", move |window, cx| {
        // Fails when the tab was closed.
        let _ = panel.update(cx, |panel, cx| panel.edit(id, window, cx));
    });
    menu.submenu("Start", window, cx, move |menu, _, cx| start_menu(menu, task.project, Some(id), cx))
        .item(edit)
        .separator()
        .item(to("Move to the top", 0, at == 0))
        .item(to("Move up", at.saturating_sub(1), at == 0).action(Box::new(MoveTaskUp)))
        .item(to("Move down", at + 1, at == last).action(Box::new(MoveTaskDown)))
        .item(to("Move to the end", last, at == last))
        .separator()
        .item(item("Delete…", move |window, cx| delete_task(id, window, cx)).danger())
}

pub fn delete_task(id: TaskId, window: &mut Window, cx: &mut App) {
    let core = Core::global(cx);
    let Some(task) = core.read(cx).snapshot.tasks.iter().find(|t| t.id == id) else { return };
    dialogs::confirm(
        format!("Delete “{}”?", model::flow::task_title(task)),
        "It leaves the queue. No session has started it.",
        "Delete",
        Request::RemoveTask { task: id },
        window,
        cx,
    );
}

/// Who can take over the work of an agent.
pub fn hand_over_menu(
    menu: PopupMenu,
    id: &AgentId,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let id = id.clone();
    let to = move |label: &str, backend: &str, model: Option<String>| {
        let choice = AgentChoice { backend: Some(backend.into()), model, effort: None };
        request(label.to_owned(), Request::SwitchAgent { agent: id.clone(), choice })
    };
    backends_menu(menu, to, window, cx)
}

/// Every agent and model that is set up. `to` gets the label, the backend and
/// the model.
fn backends_menu(
    menu: PopupMenu,
    to: impl Fn(&str, &str, Option<String>) -> PopupMenuItem + Clone + 'static,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let backends = Core::global(cx).read(cx).backends.clone();
    if backends.is_empty() {
        return menu.label("No other agents are set up");
    }
    backends.into_iter().fold(menu, |menu, backend| {
        if backend.models.is_empty() {
            return menu.item(to(&backend.name, &backend.name, None));
        }
        let to = to.clone();
        menu.submenu(backend.name.clone(), window, cx, move |menu, _, _| {
            let default = match &backend.default_model {
                Some(model) => format!("Default ({model})"),
                None => "Default".into(),
            };
            let menu = menu.item(to(&default, &backend.name, None)).separator();
            backend
                .models
                .iter()
                .fold(menu, |menu, model| menu.item(to(model, &backend.name, Some(model.clone()))))
        })
    })
}

pub fn open_agent_item(agent: &Agent) -> PopupMenuItem {
    let id = agent.id.clone();
    let label = format!("{}: {} ({})", agent.role, agent.title, model::agent_state(agent).to_lowercase());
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
    let menu = open_in::items(menu, &open_in::agent_dir(&agent)).separator();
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

/// The sessions that can be started in a project: one item for each kind or,
/// with several folders, for each kind and folder.
pub fn new_session_menu(menu: PopupMenu, project: ProjectId, cx: &App) -> PopupMenu {
    let core = Core::global(cx);
    let Some(project) = core.read(cx).snapshot.project(project) else { return menu };
    let start = |label: String, kind: SessionKind, folder: FolderId| {
        item(label, move |window, cx| {
            Workspace::defer(window, cx, move |w, window, cx| w.start(kind, folder, None, None, window, cx))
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
    let tasks = item("Tasks", move |window, cx| {
        Workspace::defer(window, cx, move |w, window, cx| w.show_tasks(id, window, cx));
    });
    let memory = item("Memory", move |window, cx| {
        Workspace::defer(window, cx, move |w, window, cx| w.show_memory(id, window, cx));
    });
    let workflow = item("Workflow settings", move |window, cx| {
        Workspace::defer(window, cx, move |w, window, cx| w.show_workflow(id, window, cx));
    });
    let menu = new_session_menu(menu, id, cx)
        .separator()
        .item(tasks.icon(IconName::ListTodo))
        .item(memory.icon(IconName::BookOpen));
    let mut menu = menu.item(workflow.icon(IconName::Workflow)).separator().label("Folders");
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
    let make_primary = request("Make primary", primary).disabled(folder.primary);
    let rename = item("Rename…", move |window, cx| {
        dialogs::rename("Rename folder", &alias, false, window, cx, move |name| Request::UpdateFolder {
            folder: id,
            alias: Some(name),
            primary: false,
        })
    });
    let finder = item("Show in Finder", move |_, cx| cx.reveal_path(&path));
    let menu = menu.item(make_primary).item(rename).item(finder);
    open_in::items(menu, &open_in::folder(folder))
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
