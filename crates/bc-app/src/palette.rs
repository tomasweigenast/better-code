//! The command palette, and the choice of a folder, which works the same.

use std::cmp::Reverse;
use std::rc::Rc;

use bc_proto::{PlanRef, PlanStatus, Project, SessionKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::{ActiveTheme, Icon, IndexPath, Sizable, WindowExt, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::menus::{
    ClosePanel, NewClaudeSession, NewProject, NewShell, NextTab, OpenBackendsSettings, OpenInEditor,
    OpenMemorySettings, OpenPromptsSettings, OpenSettings, PreviousTab, QuitAndStop, ShowInbox, ShowMemory,
    ShowTasks, ShowUsage, SplitDown, SplitRight, ToggleSidebar, UseDarkAppearance, UseLightAppearance,
    UseSystemAppearance,
};
use crate::model;
use crate::names;
use crate::state_icon::{kind_icon, still_agent_icon, still_plan_icon, still_state_icon};
use crate::workspace::Workspace;

type Run = Box<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    icon: Icon,
    label: SharedString,
    detail: SharedString,
    /// Of the projects, folders and branches in its texts.
    names: Vec<String>,
    key: Option<Keystroke>,
    run: Run,
}

impl Entry {
    fn action(icon: IconName, label: &'static str, action: impl Action, window: &Window) -> Self {
        Self {
            icon: Icon::new(icon),
            label: label.into(),
            detail: SharedString::default(),
            names: vec![],
            key: window
                .highest_precedence_binding_for_action(&action)
                .and_then(|b| b.keystrokes().first().map(|k| k.inner().clone())),
            run: Box::new(move |window, cx| window.dispatch_action(action.boxed_clone(), cx)),
        }
    }

    fn item(self: &Rc<Self>) -> CommandItem {
        let entry = self.clone();
        CommandItem::new().label(self.label.clone()).keywords([self.detail.clone()]).child(move |_, cx| {
            let names: Vec<_> = entry.names.iter().map(|name| &**name).collect();
            let muted = cx.theme().muted_foreground;
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .text_sm()
                .child(entry.icon.clone().small().flex_shrink_0())
                .child(div().min_w_0().truncate().child(names::stand_out(entry.label.clone(), &names, cx)))
                .child(
                    div().flex_1().min_w_0().truncate().text_xs().text_color(muted).child(names::stand_out(
                        entry.detail.clone(),
                        &names,
                        cx,
                    )),
                )
                .children(entry.key.clone().map(|key| Kbd::new(key).outline()))
        })
    }
}

fn names_of(project: &Project) -> Vec<String> {
    let folders = project.folders.iter().map(|folder| folder.alias.clone());
    [project.name.clone()].into_iter().chain(folders).collect()
}

pub fn open_commands(window: &mut Window, cx: &mut App) {
    let core = Core::global(cx);
    let snapshot = &core.read(cx).snapshot;
    let all = snapshot.projects.iter().flat_map(|p| model::project_sessions(snapshot, p.id));
    let of_plans = snapshot.sessions.iter().filter(|s| s.running() && s.plan.is_some());
    let mut sessions: Vec<_> = all.filter(|s| !s.running() || s.plan.is_none()).chain(of_plans).collect();
    sessions.sort_by_key(|s| !s.needs_user());
    let agents = snapshot
        .agents
        .iter()
        .filter(|agent| agent.active())
        .map(|agent| {
            let id = agent.id.clone();
            Entry {
                icon: still_agent_icon(agent, cx),
                label: format!("{}: {}", agent.role, agent.title).into(),
                detail: format!("{} · {}", model::agent_state(agent), model::worker(agent)).into(),
                names: vec![],
                key: None,
                run: Box::new(move |window, cx| {
                    let id = id.clone();
                    Workspace::defer(window, cx, move |w, window, cx| w.open_agent(&id, window, cx));
                }),
            }
        })
        .collect();
    let sessions = sessions
        .into_iter()
        .map(|session| {
            let project = snapshot.project(session.project);
            let flow = snapshot.session_flow(&session.id);
            let detail = model::detail(session, project, flow);
            let id = session.id.clone();
            Entry {
                icon: still_state_icon(session, flow, cx),
                label: model::label(session).into(),
                detail: project.map_or(detail.clone(), |p| format!("{} · {detail}", p.name)).into(),
                names: project.map_or_else(Vec::new, names_of),
                key: None,
                run: Box::new(move |window, cx| {
                    let id = id.clone();
                    Workspace::defer(window, cx, move |w, window, cx| w.open(&id, None, window, cx));
                }),
            }
        })
        .collect();
    let mut plans: Vec<_> = snapshot.plans.iter().collect();
    plans.sort_by_key(|plan| (plan.status == PlanStatus::Done, Reverse(plan.created_at)));
    let plans = plans
        .into_iter()
        .map(|plan| {
            let work = PlanRef { plan: plan.id.clone(), stage: None };
            Entry {
                icon: still_plan_icon(plan, snapshot, cx),
                label: plan.label().to_owned().into(),
                detail: model::plan::describe(snapshot, plan).into(),
                names: names::of_plan(plan).into_iter().map(str::to_owned).collect(),
                key: None,
                run: Box::new(move |window, cx| {
                    let work = work.clone();
                    Workspace::defer(window, cx, move |w, window, cx| w.open_plan(&work, window, cx));
                }),
            }
        })
        .collect();
    let tasks = snapshot
        .projects
        .iter()
        .map(|project| {
            let id = project.id;
            let waiting = snapshot.tasks(id).count();
            Entry {
                icon: Icon::new(IconName::ListTodo),
                label: format!("Tasks of {}", project.name).into(),
                detail: if waiting == 0 { "".into() } else { format!("{waiting} in the queue").into() },
                names: vec![project.name.clone()],
                key: None,
                run: Box::new(move |window, cx| {
                    Workspace::defer(window, cx, move |w, window, cx| w.show_tasks(id, window, cx));
                }),
            }
        })
        .collect();
    let memories = snapshot
        .projects
        .iter()
        .map(|project| {
            let id = project.id;
            let detail = snapshot.memory(id).map(crate::model::memory::summary).unwrap_or_default();
            Entry {
                icon: Icon::new(IconName::BookOpen),
                label: format!("Memory of {}", project.name).into(),
                detail: detail.into(),
                names: vec![project.name.clone()],
                key: None,
                run: Box::new(move |window, cx| {
                    Workspace::defer(window, cx, move |w, window, cx| w.show_memory(id, window, cx));
                }),
            }
        })
        .collect();
    let actions = vec![
        Entry::action(IconName::Bot, "New Claude session", NewClaudeSession, window),
        Entry::action(IconName::SquareTerminal, "New shell", NewShell, window),
        Entry::action(IconName::FolderPlus, "New project…", NewProject, window),
        Entry::action(IconName::Inbox, "Show inbox", ShowInbox, window),
        Entry::action(IconName::ListTodo, "Show tasks", ShowTasks, window),
        Entry::action(IconName::BookOpen, "Show memory", ShowMemory, window),
        Entry::action(IconName::CircleDollarSign, "Show usage", ShowUsage, window),
        Entry::action(IconName::ExternalLink, "Open in editor", OpenInEditor, window),
        Entry::action(IconName::PanelRight, "New shell on the right", SplitRight, window),
        Entry::action(IconName::PanelBottom, "New shell below", SplitDown, window),
        Entry::action(IconName::Close, "Close tab", ClosePanel, window),
        Entry::action(IconName::ChevronRight, "Next tab", NextTab, window),
        Entry::action(IconName::ChevronLeft, "Previous tab", PreviousTab, window),
        Entry::action(IconName::PanelLeft, "Toggle sidebar", ToggleSidebar, window),
        Entry::action(IconName::Settings, "Settings", OpenSettings, window),
        Entry::action(IconName::BookOpen, "Settings: memory", OpenMemorySettings, window),
        Entry::action(IconName::MessageCircle, "Settings: prompts", OpenPromptsSettings, window),
        Entry::action(IconName::SquareTerminal, "Settings: backends", OpenBackendsSettings, window),
        Entry::action(IconName::Monitor, "Appearance: same as the system", UseSystemAppearance, window),
        Entry::action(IconName::Sun, "Appearance: light", UseLightAppearance, window),
        Entry::action(IconName::Moon, "Appearance: dark", UseDarkAppearance, window),
        Entry::action(IconName::CircleX, "Quit and stop everything…", QuitAndStop, window),
    ];
    let groups = vec![
        ("Sessions", sessions),
        ("Plans", plans),
        ("Agents", agents),
        ("Tasks", tasks),
        ("Memory", memories),
        ("Commands", actions),
    ];
    open("Search sessions, plans and commands", groups, window, cx);
}

/// Asks in which folder of a project a session starts. The primary one is
/// first, so Enter chooses it.
pub fn choose_folder(kind: SessionKind, mut project: Project, window: &mut Window, cx: &mut App) {
    project.folders.sort_by_key(|f| !f.primary);
    let folders = project
        .folders
        .into_iter()
        .map(|folder| Entry {
            icon: Icon::new(kind_icon(kind)),
            names: vec![folder.alias.clone()],
            label: folder.alias.into(),
            detail: model::short_path(&folder.path).into(),
            key: None,
            run: Box::new(move |window, cx| {
                Workspace::defer(window, cx, move |w, window, cx| {
                    w.start(kind, folder.id, None, None, window, cx)
                });
            }),
        })
        .collect();
    let placeholder = match kind {
        SessionKind::Claude => format!("New Claude session in {}: choose a folder", project.name),
        SessionKind::Shell => format!("New shell in {}: choose a folder", project.name),
    };
    open(placeholder, vec![("Folders", folders)], window, cx);
}

fn open(
    placeholder: impl Into<SharedString>,
    groups: Vec<(&'static str, Vec<Entry>)>,
    window: &mut Window,
    cx: &mut App,
) {
    let placeholder = placeholder.into();
    let groups: Rc<Vec<_>> = Rc::new(
        groups
            .into_iter()
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(name, entries)| (name, entries.into_iter().map(Rc::new).collect::<Vec<_>>()))
            .collect(),
    );
    let state = cx.new(|cx| CommandState::new(window, cx));
    let shown = state.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let command = groups.iter().fold(Command::new(&shown), |command, (name, entries)| {
            command.group(CommandGroup::new().label(*name).items(entries.iter().map(Entry::item)))
        });
        let run = groups.clone();
        dialog.w(rems(38.).to_pixels(window.rem_size())).close_button(false).p_0().child(
            command
                .placeholder(placeholder.clone())
                .aria_label(placeholder.clone())
                .bordered(false)
                .max_h(rems(26.))
                .empty(|_, _, _| "Nothing found")
                .on_confirm(move |at: IndexPath, window, cx| {
                    let Some(entry) = run.get(at.section).and_then(|(_, e)| e.get(at.row)).cloned() else {
                        return;
                    };
                    window.close_dialog(cx);
                    // Once the dialog is gone: commands do nothing under one.
                    window.defer(cx, move |window, cx| (entry.run)(window, cx));
                }),
        )
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}
