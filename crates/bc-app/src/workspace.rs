//! The window: the sidebar and the tabs, kept in step with the core.

mod layout;
mod skin;

use std::collections::HashSet;
use std::rc::Rc;

use bc_proto::{
    Agent, AgentId, Flow, FlowId, FlowStart, FolderId, Place, Plan, PlanRef, ProjectId, Reply, Request,
    Session, SessionId, SessionKind, Stage, StartSession,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{
    DockArea, DockEvent, DockPlacement, InsertTarget, NodeId, PaneRef, PanelId, PanelInfo, PanelStyle,
    panel_handle, register_panel,
};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme, Placement, Sizable, TitleBar, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::agent_panel::{self, AgentPanel};
use crate::appearance;
use crate::core::Core;
use crate::empty;
use crate::inbox::{self, InboxPanel};
use crate::memory_panel::{self, MemoryPanel};
use crate::menus::{CommandPalette, ToggleSidebar, new_menu};
use crate::model::{self, WaitKey};
use crate::motion;
use crate::names;
use crate::palette;
use crate::plan_panel::{self, PlanPanel};
use crate::project_dialog;
use crate::review_panel::{self, ReviewPanel};
use crate::review_window;
use crate::session_panel::{self, SessionPanel};
use crate::settings_panel::{self, Page, SettingsPanel};
use crate::sidebar::{Selected, Sidebar};
use crate::sizes;
use crate::sound;
use crate::tasks_panel::{self, TasksPanel};
use crate::usage_panel::{self, UsagePanel};

/// Window dimensions, so in pixels.
const SIDEBAR: Pixels = px(270.);
const SIDEBAR_RANGE: std::ops::Range<Pixels> = px(200.)..px(480.);

struct GlobalWorkspace {
    window: AnyWindowHandle,
    workspace: WeakEntity<Workspace>,
}

impl Global for GlobalWorkspace {}

pub struct Workspace {
    core: Entity<Core>,
    area: Entity<DockArea>,
    sidebar: Entity<Sidebar>,
    split: Entity<ResizableState>,
    sidebar_open: bool,
    sidebar_width: Pixels,
    /// The tab that had the focus last.
    current: Option<PanelId>,
    /// The project chosen in the sidebar, for when there is no current session.
    project: Option<ProjectId>,
    restore: Restore,
    save: Option<Task<()>>,
    /// What waited for the user at the last look, to tell what is new.
    waits: Option<HashSet<WaitKey>>,
    /// The turns that ended and that the core was told that the user saw.
    looked_at: HashSet<WaitKey>,
    _subscriptions: Vec<Subscription>,
}

/// The saved layout is loaded once, and nothing is saved before that.
enum Restore {
    Pending,
    Loading,
    Done,
}

pub fn register_panels(cx: &mut App) {
    let id = |info: &PanelInfo, key: &str| match info {
        PanelInfo::Panel(info) => info[key].as_str().unwrap_or_default().to_owned(),
        _ => String::new(),
    };
    register_panel(cx, session_panel::PANEL_NAME, move |context, window, cx| {
        let id = id(context.info(), "session");
        panel_handle(cx.new(|cx| SessionPanel::new(id, window, cx)))
    });
    register_panel(cx, agent_panel::PANEL_NAME, move |context, window, cx| {
        let id = id(context.info(), "agent");
        panel_handle(cx.new(|cx| AgentPanel::new(id, window, cx)))
    });
    register_panel(cx, review_panel::PANEL_NAME, move |context, window, cx| {
        let id = id(context.info(), "review");
        panel_handle(cx.new(|cx| ReviewPanel::new(id, window, cx)))
    });
    register_panel(cx, plan_panel::PANEL_NAME, move |context, window, cx| {
        let id = id(context.info(), "plan");
        panel_handle(cx.new(|cx| PlanPanel::new(id, window, cx)))
    });
    register_panel(cx, tasks_panel::PANEL_NAME, |context, window, cx| {
        let project = match context.info() {
            PanelInfo::Panel(info) => info["tasks"].as_i64().unwrap_or_default(),
            _ => 0,
        };
        panel_handle(cx.new(|cx| TasksPanel::new(project, window, cx)))
    });
    register_panel(cx, inbox::PANEL_NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| InboxPanel::new(window, cx)))
    });
    register_panel(cx, memory_panel::PANEL_NAME, |context, window, cx| {
        let project = match context.info() {
            PanelInfo::Panel(info) => info["memory"].as_i64().unwrap_or_default(),
            _ => 0,
        };
        panel_handle(cx.new(|cx| MemoryPanel::new(project, window, cx)))
    });
    register_panel(cx, usage_panel::PANEL_NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| UsagePanel::new(window, cx)))
    });
    register_panel(cx, settings_panel::PANEL_NAME, |_, window, cx| {
        panel_handle(cx.new(|cx| SettingsPanel::new(window, cx)))
    });
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let (area, skin) = skin::dock_area("workspace", window, cx);
        skin.set_panel_style(PanelStyle::TabBar, cx);
        skin.set_close_button_visible(true, cx);
        skin.set_toggle_button_visible(false, cx);
        area.update(cx, |area, cx| area.set_center_emptiable(true, window, cx));
        cx.set_global(GlobalWorkspace { window: window.window_handle(), workspace: cx.weak_entity() });

        // The core may have answered before there was a window.
        cx.defer_in(window, |this, window, cx| this.core_changed(window, cx));
        let subscriptions = vec![
            cx.observe_in(&core, window, |this, _, window, cx| this.core_changed(window, cx)),
            cx.subscribe_in(&area, window, |this, _, event, _, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.save_later(cx);
                    this.current_changed(cx);
                }
            }),
            cx.observe_window_activation(window, |this, _, cx| this.looked(cx)),
            cx.observe_window_bounds(window, |_, window, cx| {
                sizes::window_changed(sizes::WINDOW, window, cx)
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                appearance::system_changed(window.appearance(), cx);
            }),
            cx.on_app_quit(|this, cx| {
                let saved = this.save.take().map(|_| Core::request(this.layout_request(cx), cx));
                // The window is saved when it stops moving; this is for a move that did not stop yet.
                let windows = sizes::flush_windows(cx);
                async move {
                    // The app ends anyway; the layout is only a comfort.
                    if let Some(saved) = saved {
                        let _ = saved.await;
                    }
                    for window in windows {
                        let _ = window.await;
                    }
                }
            }),
        ];
        Self {
            sidebar: cx.new(|cx| Sidebar::new(core.clone(), cx)),
            core,
            area,
            split: cx.new(|_| ResizableState::default()),
            sidebar_open: true,
            sidebar_width: SIDEBAR,
            current: None,
            project: None,
            restore: Restore::Pending,
            save: None,
            waits: None,
            looked_at: HashSet::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Runs `f` with the workspace of a window, once whatever is being
    /// updated now is done.
    /// It always runs in the main window: a review in a window of its own asks
    /// for the sessions and plans of the main one too. That window may cover
    /// it, so the main one comes to the front.
    pub fn defer(
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(global) = cx.try_global::<GlobalWorkspace>() else { return };
        let (main, workspace) = (global.window, global.workspace.clone());
        let elsewhere = !Self::is_main(window, cx);
        cx.defer(move |cx| {
            // Fails when the main window is closing.
            let _ = main.update(cx, |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| f(workspace, window, cx));
                if elsewhere {
                    window.activate_window();
                }
            });
        });
    }

    /// Whether this is the window with the tabs, not one of a review.
    pub fn is_main(window: &Window, cx: &App) -> bool {
        cx.try_global::<GlobalWorkspace>()
            .is_some_and(|global| global.window.window_id() == window.window_handle().window_id())
    }

    /// Handles an action wherever the focus is, except under a dialog.
    pub fn on_action<A: Action + Clone>(
        cx: &mut App,
        run: impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let run = Rc::new(run);
        cx.on_action(move |action: &A, cx| {
            let (action, run) = (action.clone(), run.clone());
            cx.defer(move |cx| {
                let Some(global) = cx.try_global::<GlobalWorkspace>() else { return };
                let (window, workspace) = (global.window, global.workspace.clone());
                let _ = window.update(cx, |_, window, cx| {
                    if !window.has_active_dialog(cx) {
                        let _ = workspace.update(cx, |workspace, cx| run(workspace, &action, window, cx));
                    }
                });
            });
        });
    }

    /// Goes to what a notification was about, from outside of the window.
    pub fn show_notified(tag: String, cx: &mut App) {
        let Some(global) = cx.try_global::<GlobalWorkspace>() else { return };
        let (window, workspace) = (global.window, global.workspace.clone());
        let _ = window.update(cx, |_, window, cx| {
            window.activate_window();
            let _ = workspace.update(cx, |w, cx| {
                let snapshot = &w.core.read(cx).snapshot;
                let review = snapshot.flows.iter().find(|f| model::flow_key(&f.id) == tag);
                let review = review.filter(|f| f.stage == Stage::Approval).map(|f| f.id.clone());
                let plan = snapshot.plans.iter().find(|p| model::plan_key(&p.id) == tag);
                let plan = plan.map(|p| PlanRef { plan: p.id.clone(), stage: None });
                let asked = snapshot.questions.iter().find(|q| model::question_key(q.id) == tag);
                let asked = asked.and_then(|q| snapshot.session(q.session.as_ref()?));
                let asked = asked.filter(|s| s.running()).map(|s| s.id.clone());
                if let Some(session) = asked {
                    w.open_questions(&session, window, cx);
                } else if snapshot.session(&tag).is_some() {
                    w.open(&tag, None, window, cx);
                } else if let Some(flow) = review {
                    w.open_review(&flow, window, cx);
                } else if let Some(work) = plan {
                    w.open_plan(&work, window, cx);
                } else if model::inbox(snapshot).iter().any(|wait| wait.key().0 == tag) {
                    w.show_inbox(window, cx);
                }
            });
        });
    }

    // Tabs. The dock is the only one that knows which there are.

    pub fn panels(&self, cx: &App) -> Vec<PanelId> {
        let area = self.area.read(cx);
        area.layout(DockPlacement::Center).map(|tree| tree.panels().collect()).unwrap_or_default()
    }

    pub fn panel<P: 'static>(&self, id: PanelId, cx: &App) -> Option<Entity<P>> {
        self.area.read(cx).panel(id)?.view().downcast().ok()
    }

    /// The tabs of a kind.
    fn all<P: 'static>(&self, cx: &App) -> Vec<Entity<P>> {
        self.panels(cx).into_iter().filter_map(|id| self.panel(id, cx)).collect()
    }

    /// The group of tabs with a panel, its panels and the one it shows.
    pub fn group_of(&self, panel: PanelId, cx: &App) -> Option<(NodeId, Vec<PanelId>, usize)> {
        let tree = self.area.read(cx).layout(DockPlacement::Center)?;
        let node = tree.find_panel_node(panel)?;
        match tree.find_node(node)?.kind() {
            PaneRef::Tabs { panels, active_ix } => Some((node, panels.to_vec(), active_ix)),
            PaneRef::Split { .. } => None,
        }
    }

    /// The tab that commands act on: the last one with the focus, or what is
    /// now in its place.
    pub fn current(&self, cx: &App) -> Option<PanelId> {
        let all = self.panels(cx);
        let panel = self.current.filter(|id| all.contains(id)).or_else(|| all.first().copied())?;
        let (_, panels, active) = self.group_of(panel, cx)?;
        panels.get(active).copied()
    }

    pub(crate) fn current_session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        let panel = self.panel::<SessionPanel>(self.current(cx)?, cx)?;
        self.core.read(cx).snapshot.session(panel.read(cx).session_id())
    }

    /// The work whose changes are being reviewed.
    pub(crate) fn current_review<'a>(&self, cx: &'a App) -> Option<&'a Flow> {
        let panel = self.panel::<ReviewPanel>(self.current(cx)?, cx)?;
        self.core.read(cx).snapshot.flow(panel.read(cx).flow_id())
    }

    fn current_plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        let panel = self.panel::<PlanPanel>(self.current(cx)?, cx)?;
        self.core.read(cx).snapshot.plan(panel.read(cx).plan_id())
    }

    fn current_agent<'a>(&self, cx: &'a App) -> Option<&'a Agent> {
        let panel = self.panel::<AgentPanel>(self.current(cx)?, cx)?;
        self.core.read(cx).snapshot.agent(panel.read(cx).agent_id())
    }

    pub fn set_current(&mut self, panel: PanelId, cx: &mut Context<Self>) {
        self.current = Some(panel);
        self.current_changed(cx);
    }

    fn current_changed(&mut self, cx: &mut Context<Self>) {
        let mut selected = None;
        if let Some(session) = self.current_session(cx) {
            self.project = Some(session.project);
            selected = Some(Selected::Session(session.id.clone()));
        } else if let Some(flow) = self.current_review(cx) {
            self.project = Some(flow.project);
            selected = match (&flow.plan, &flow.session) {
                (Some(of), _) => Some(Selected::Plan(of.plan.clone())),
                (None, session) => session.clone().map(Selected::Session),
            };
        } else if let Some(plan) = self.current_plan(cx) {
            self.project = Some(plan.project);
            selected = Some(Selected::Plan(plan.id.clone()));
        } else if let Some(agent) = self.current_agent(cx) {
            self.project = Some(agent.project);
            selected = Some(Selected::Agent(agent.id.clone()));
        } else if let Some(current) = self.current(cx) {
            if self.panel::<InboxPanel>(current, cx).is_some() {
                selected = Some(Selected::Inbox);
            } else if self.panel::<SettingsPanel>(current, cx).is_some() {
                selected = Some(Selected::Settings);
            } else if let Some(tasks) = self.panel::<TasksPanel>(current, cx) {
                let project = tasks.read(cx).project_id();
                self.project = Some(project);
                selected = Some(Selected::Tasks(project));
            } else if let Some(memory) = self.panel::<MemoryPanel>(current, cx) {
                let project = memory.read(cx).project_id();
                self.project = Some(project);
                selected = Some(Selected::Memory(project));
            }
        }
        self.sidebar.update(cx, |sidebar, cx| sidebar.select(selected, cx));
        self.looked(cx);
        cx.notify();
    }

    fn select(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        self.area.update(cx, |area, cx| area.select_panel(panel, window, cx));
        let focus = self.area.read(cx).panel(panel).map(|panel| panel.focus_handle(cx));
        if let Some(focus) = focus {
            window.focus(&focus, cx);
        }
        self.set_current(panel, cx);
    }

    /// Adds a tab after the current one, or in a new group beside it.
    fn add<P: component::dock::Panel>(
        &mut self,
        panel: Entity<P>,
        beside: Option<Placement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = PanelId::from(panel.entity_id());
        let group = self.current(cx).and_then(|current| self.group_of(current, cx));
        // The dock adds to its first group, which must go back to its tab.
        let first = self.panels(cx).first().and_then(|first| self.group_of(*first, cx));
        let shown = first.map(|(_, panels, active)| panels[active]);
        self.area.update(cx, |area, cx| {
            area.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
            match (group, beside) {
                (Some((node, ..)), Some(side)) => area.split_at(node, id, side, window, cx),
                (Some((node, _, active)), None) => {
                    let target = InsertTarget::Tabs { node, ix: Some(active + 1), activate: true };
                    area.move_panel(id, target, window, cx);
                }
                (None, _) => {}
            }
            if let Some(shown) = shown {
                area.select_panel(shown, window, cx);
            }
        });
        self.select(id, window, cx);
    }

    /// Goes to the tab of a session, opening it if needed.
    pub fn open(
        &mut self,
        id: &SessionId,
        beside: Option<Placement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.session_panel(id, cx) {
            Some(panel) => self.select(panel.entity_id().into(), window, cx),
            None => {
                let panel = cx.new(|cx| SessionPanel::new(id.clone(), window, cx));
                self.add(panel, beside, window, cx);
            }
        }
    }

    /// Goes to the tab of a session, to answer what it asks.
    fn open_questions(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.open(id, None, window, cx);
        if let Some(panel) = self.session_panel(id, cx) {
            panel.update(cx, |panel, cx| panel.show_questions(window, cx));
        }
    }

    fn session_panel(&self, id: &SessionId, cx: &App) -> Option<Entity<SessionPanel>> {
        self.all::<SessionPanel>(cx).into_iter().find(|p| p.read(cx).session_id() == id)
    }

    /// Goes to the tab of an agent, opening it if needed.
    pub fn open_agent(&mut self, id: &AgentId, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.all::<AgentPanel>(cx).into_iter().find(|p| p.read(cx).agent_id() == id);
        match open {
            Some(panel) => self.select(panel.entity_id().into(), window, cx),
            None => {
                let panel = cx.new(|cx| AgentPanel::new(id.clone(), window, cx));
                self.add(panel, None, window, cx);
            }
        }
    }

    /// Goes to the tab with the changes of a session that wait for approval.
    pub fn open_review(&mut self, id: &FlowId, window: &mut Window, cx: &mut Context<Self>) {
        // It may have been decided meanwhile.
        if !self.core.read(cx).snapshot.flow(id).is_some_and(review_panel::shows) {
            return;
        }
        if review_window::wanted(cx) {
            return review_window::open(id.clone(), cx);
        }
        let open = self.all::<ReviewPanel>(cx).into_iter().find(|p| p.read(cx).flow_id() == id);
        match open {
            Some(panel) => self.select(panel.entity_id().into(), window, cx),
            None => {
                let panel = cx.new(|cx| ReviewPanel::new(id.clone(), window, cx));
                self.add(panel, None, window, cx);
            }
        }
    }

    /// Goes to the tab of a plan, opening it if needed, and to one of its
    /// stages if the work is of one.
    pub fn open_plan(&mut self, work: &PlanRef, window: &mut Window, cx: &mut Context<Self>) {
        if self.core.read(cx).snapshot.plan(&work.plan).is_none() {
            return;
        }
        let open = self.all::<PlanPanel>(cx).into_iter().find(|p| *p.read(cx).plan_id() == work.plan);
        let panel = match open {
            Some(panel) => {
                self.select(panel.entity_id().into(), window, cx);
                panel
            }
            None => {
                let panel = cx.new(|cx| PlanPanel::new(work.plan.clone(), window, cx));
                self.add(panel.clone(), None, window, cx);
                panel
            }
        };
        if let Some(stage) = &work.stage {
            panel.update(cx, |panel, cx| panel.show_stage(stage, window, cx));
        }
    }

    pub fn show_tasks(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.all::<TasksPanel>(cx).into_iter().find(|p| p.read(cx).project_id() == project);
        match open {
            Some(panel) => self.select(panel.entity_id().into(), window, cx),
            None => {
                let panel = cx.new(|cx| TasksPanel::new(project, window, cx));
                self.add(panel, None, window, cx);
            }
        }
    }

    /// Goes to the memory of a project, opening it if needed.
    pub fn show_memory(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.all::<MemoryPanel>(cx).into_iter().find(|p| p.read(cx).project_id() == project);
        match open {
            Some(panel) => self.select(panel.entity_id().into(), window, cx),
            None => {
                let panel = cx.new(|cx| MemoryPanel::new(project, window, cx));
                self.add(panel, None, window, cx);
            }
        }
    }

    pub fn show_current_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_project(cx) {
            Some(project) => self.show_memory(project, window, cx),
            None => project_dialog::open(vec![], window, cx),
        }
    }

    pub fn show_current_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_project(cx) {
            Some(project) => self.show_tasks(project, window, cx),
            None => project_dialog::open(vec![], window, cx),
        }
    }

    /// Goes to the settings of what happens with the work in a project.
    pub fn show_workflow(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        self.show(SettingsPanel::new, window, cx)
            .update(cx, |settings, cx| settings.show_workflow(project, cx));
    }

    /// Goes to the only tab of its kind, opening it if needed.
    fn show<P: component::dock::Panel>(
        &mut self,
        new: impl FnOnce(&mut Window, &mut Context<P>) -> P,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<P> {
        if let Some(open) = self.panels(cx).into_iter().find_map(|id| self.panel::<P>(id, cx)) {
            self.select(open.entity_id().into(), window, cx);
            return open;
        }
        let panel = cx.new(|cx| new(window, cx));
        self.add(panel.clone(), None, window, cx);
        panel
    }

    pub fn show_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(InboxPanel::new, window, cx);
    }

    pub fn show_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(UsagePanel::new, window, cx);
    }

    pub fn show_settings(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.show(SettingsPanel::new, window, cx).update(cx, |settings, cx| settings.show(page, cx));
    }

    pub fn close(&mut self, panel: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let was_current = self.current(cx) == Some(panel);
        let neighbour = self.group_of(panel, cx).and_then(|(_, panels, _)| {
            let ix = panels.iter().position(|id| *id == panel)?;
            panels.get(ix + 1).or_else(|| panels.get(ix.checked_sub(1)?)).copied()
        });
        if let Some(session) = self.panel::<SessionPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(session, window, cx));
        } else if let Some(agent) = self.panel::<AgentPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(agent, window, cx));
        } else if let Some(inbox) = self.panel::<InboxPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(inbox, window, cx));
        } else if let Some(usage) = self.panel::<UsagePanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(usage, window, cx));
        } else if let Some(settings) = self.panel::<SettingsPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(settings, window, cx));
        } else if let Some(tasks) = self.panel::<TasksPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(tasks, window, cx));
        } else if let Some(memory) = self.panel::<MemoryPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(memory, window, cx));
        } else if let Some(review) = self.panel::<ReviewPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(review, window, cx));
        } else if let Some(plan) = self.panel::<PlanPanel>(panel, cx) {
            self.area.update(cx, |area, cx| area.remove_panel(plan, window, cx));
        }
        if was_current {
            match neighbour.or_else(|| self.current(cx)) {
                Some(next) => self.select(next, window, cx),
                None => self.current_changed(cx),
            }
        }
    }

    pub fn close_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current(cx) {
            Some(panel) => self.close(panel, window, cx),
            None => window.remove_window(),
        }
    }

    pub fn select_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.current(cx).and_then(|current| self.group_of(current, cx));
        if let Some(panel) = group.and_then(|(_, panels, _)| panels.get(ix).copied()) {
            self.select(panel, window, cx);
        }
    }

    pub fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.current(cx).and_then(|current| self.group_of(current, cx));
        if let Some((_, panels, active)) = group {
            let next = (active as isize + step).rem_euclid(panels.len() as isize);
            self.select(panels[next as usize], window, cx);
        }
    }

    // Sessions.

    pub fn choose_project(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        self.project = Some(project);
        cx.notify();
    }

    /// Where a new session goes: the project of the current one, or else the
    /// last one that was used.
    fn current_project(&self, cx: &App) -> Option<ProjectId> {
        let snapshot = &self.core.read(cx).snapshot;
        self.project
            .filter(|id| snapshot.project(*id).is_some())
            .or_else(|| snapshot.projects.first().map(|p| p.id))
    }

    /// Starts a session in the current project, asking for the folder if
    /// there are several.
    pub fn new_session(&mut self, kind: SessionKind, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.current_project(cx);
        let snapshot = &self.core.read(cx).snapshot;
        let Some(project) = project.and_then(|id| snapshot.project(id)).cloned() else {
            return project_dialog::open(vec![], window, cx);
        };
        match project.folders.as_slice() {
            [folder] => self.start(kind, folder.id, None, None, window, cx),
            _ => palette::choose_folder(kind, project, window, cx),
        }
    }

    /// Starts a session in `folder`. With `beside_session`, the core starts it
    /// in the directory where that session works, and `folder` is the fallback.
    pub fn start(
        &mut self,
        kind: SessionKind,
        folder: FolderId,
        beside_session: Option<SessionId>,
        beside: Option<Placement>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let near = self.current(cx).and_then(|id| self.panel::<SessionPanel>(id, cx));
        let size = near.and_then(|panel| panel.read(cx).size(cx)).unwrap_or_default();
        let place = Place::Folder(folder);
        let start = StartSession { place, kind, name: None, args: vec![], size, beside: beside_session };
        Core::perform(Request::StartSession(start), window, cx, move |reply, window, cx| {
            let Reply::Session(session) = reply else { return };
            let id = session.id.clone();
            Core::global(cx).update(cx, |core, cx| core.add(*session, cx));
            Self::defer(window, cx, move |this, window, cx| this.open(&id, beside, window, cx));
        });
    }

    /// Starts a session that works on something of the queue.
    pub fn start_work(
        &mut self,
        folder: FolderId,
        start: FlowStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (place, kind) = (Place::Folder(folder), SessionKind::Claude);
        let session =
            StartSession { place, kind, name: None, args: vec![], size: Default::default(), beside: None };
        Core::perform(Request::StartSession(session), window, cx, move |reply, window, cx| {
            let Reply::Session(session) = reply else { return };
            let flow = Request::StartFlow { session: session.id.clone(), start };
            Core::global(cx).update(cx, |core, cx| core.add(*session, cx));
            Core::send(flow, window, cx);
        });
    }

    /// Starts a shell beside the current session, where that session works.
    pub fn split(&mut self, side: Placement, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_session(cx).map(|s| (s.id.clone(), s.folder)) {
            Some((id, folder)) => self.start(SessionKind::Shell, folder, Some(id), Some(side), window, cx),
            None => self.new_session(SessionKind::Shell, window, cx),
        }
    }

    /// Runs an ended session again, in its tab.
    pub fn resume(&mut self, id: &SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.open(id, None, window, cx);
        if let Some(panel) = self.session_panel(id, cx) {
            panel.update(cx, |panel, cx| panel.resume(window, cx));
        }
    }

    // The core.

    fn core_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = self.core.read(cx);
        if !core.is_connected() {
            return cx.notify();
        }
        if matches!(self.restore, Restore::Pending) {
            self.restore(window, cx);
        }
        self.close_removed(window, cx);
        self.notify_waits(window, cx);
        self.current_changed(cx);
    }

    fn close_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for panel in self.all::<SessionPanel>(cx) {
            if self.core.read(cx).snapshot.session(panel.read(cx).session_id()).is_none() {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
        for panel in self.all::<AgentPanel>(cx) {
            if self.core.read(cx).snapshot.agent(panel.read(cx).agent_id()).is_none() {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
        for panel in self.all::<TasksPanel>(cx) {
            if self.core.read(cx).snapshot.project(panel.read(cx).project_id()).is_none() {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
        for panel in self.all::<MemoryPanel>(cx) {
            if self.core.read(cx).snapshot.project(panel.read(cx).project_id()).is_none() {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
        for panel in self.all::<PlanPanel>(cx) {
            if self.core.read(cx).snapshot.plan(panel.read(cx).plan_id()).is_none() {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
        for panel in self.all::<ReviewPanel>(cx) {
            let flow = self.core.read(cx).snapshot.flow(panel.read(cx).flow_id());
            if !flow.is_some_and(review_panel::shows) {
                self.close(panel.entity_id().into(), window, cx);
            }
        }
    }

    /// The waits that the current tab shows by itself.
    fn seen(&self, cx: &App) -> Vec<String> {
        let review = self.current_review(cx).map(|s| model::flow_key(&s.id));
        let session = self.current_session(cx).map(|s| {
            let snapshot = &self.core.read(cx).snapshot;
            let flow = snapshot.session_flow(&s.id).map(|f| model::flow_key(&f.id));
            let asked = snapshot.questions.iter().filter(|q| q.session.as_ref() == Some(&s.id));
            let asked = asked.map(|q| model::question_key(q.id));
            std::iter::once(s.id.clone()).chain(flow).chain(asked)
        });
        let plan = self.current_plan(cx).map(|p| model::plan_key(&p.id));
        session.into_iter().flatten().chain(review).chain(plan).collect()
    }

    fn notify_waits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = &self.core.read(cx).snapshot;
        let inbox = model::inbox(snapshot);
        let waits = model::wait_keys(&inbox);
        // The first look finds what waited already.
        let before = self.waits.replace(waits.clone()).unwrap_or_else(|| waits.clone());
        // What the user is looking at says it by itself.
        let active = window.is_window_active();
        let seen = if active { self.seen(cx) } else { vec![] };
        let in_inbox =
            active && self.current(cx).is_some_and(|id| self.panel::<InboxPanel>(id, cx).is_some());
        // The sound is for every new wait, also for those that are being looked at.
        if snapshot.settings.sound && inbox.iter().any(|wait| !before.contains(&wait.key())) {
            sound::ring(cx);
        }
        let new: Vec<_> = inbox
            .iter()
            .filter(|wait| !in_inbox && !before.contains(&wait.key()) && !seen.contains(&wait.key().0))
            .map(|wait| SystemNotification {
                tag: wait.key().0.into(),
                title: wait.title(snapshot).into(),
                body: model::plain(&wait.message()).into(),
                actions: vec![],
            })
            .collect();
        let answered: Vec<_> =
            before.difference(&waits).filter(|(id, _)| !waits.iter().any(|(w, _)| w == id)).collect();
        for (id, _) in answered {
            cx.dismiss_system_notification(id).detach();
        }
        if !new.is_empty() && !window.is_window_active() {
            window.request_attention();
        }
        for notification in new {
            cx.show_system_notification(notification);
        }
    }

    /// Takes back the notification of the session that is being looked at, and
    /// its wait too if it only ended its turn.
    fn looked(&mut self, cx: &mut Context<Self>) {
        if cx.active_window().is_none() {
            return;
        }
        for id in self.seen(cx) {
            cx.dismiss_system_notification(&id).detach();
        }
        let core = self.core.read(cx);
        // Only the ones that the core did not change yet.
        self.looked_at.retain(|(id, since)| {
            core.snapshot.session(id).is_some_and(|s| s.live.since == *since && s.ended_turn())
        });
        let current = self.current_session(cx).filter(|s| core.is_connected() && s.ended_turn());
        let Some(session) = current.filter(|s| model::waits(&core.snapshot, s)) else { return };
        let (session, since) = (session.id.clone(), session.live.since);
        if self.looked_at.insert((session.clone(), since)) {
            // If the core refuses it, something newer waits, and its change comes.
            Core::request(Request::Seen { session, since }, cx).detach();
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        self.save_later(cx);
        cx.notify();
    }

    fn render_title(&self, title: String, project: Option<&str>, cx: &App) -> impl IntoElement {
        let side = || h_flex().flex_1();
        h_flex()
            .flex_1()
            .min_w_0()
            .pr_2()
            .child(
                side().child(
                    Button::new("toggle-sidebar")
                        .ghost()
                        .small()
                        .icon(IconName::PanelLeft)
                        .tooltip_with_action("Toggle sidebar", &ToggleSidebar, None)
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSidebar), cx)),
                ),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(names::stand_out(title, project.as_slice(), cx)),
            )
            .child(
                side()
                    .justify_end()
                    .gap_1()
                    .child(
                        Button::new("new")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("New…")
                            .dropdown_menu(|menu, _, _| new_menu(menu)),
                    )
                    .child(
                        Button::new("commands")
                            .ghost()
                            .small()
                            .icon(IconName::Search)
                            .tooltip_with_action("Command palette", &CommandPalette, None)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(CommandPalette), cx)),
                    ),
            )
    }

    /// And the project that it names.
    fn title(&self, cx: &App) -> (String, Option<String>) {
        let snapshot = &self.core.read(cx).snapshot;
        let tasks = || {
            let tasks = self.current(cx).and_then(|id| self.panel::<TasksPanel>(id, cx))?;
            Some(("Tasks".into(), tasks.read(cx).project_id()))
        };
        let current = self.current_session(cx).map(|s| (model::label(s), s.project));
        let current = current
            .or_else(|| self.current_review(cx).map(|flow| (model::flow_whose(snapshot, flow), flow.project)))
            .or_else(|| self.current_plan(cx).map(|plan| (plan.label().to_owned(), plan.project)))
            .or_else(tasks);
        let Some((label, project)) = current else { return ("better-code".into(), None) };
        match snapshot.project(project) {
            Some(project) => (format!("{label} — {}", project.name), Some(project.name.clone())),
            None => ("better-code".into(), None),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, project) = self.title(cx);
        window.set_window_title(&title);
        let center = if self.area.read(cx).is_empty(DockPlacement::Center, cx) {
            let (state, view) = empty::render(self.core.read(cx), self.current_project(cx), cx);
            motion::fade_in(state, view, cx).into_any_element()
        } else {
            self.area.clone().into_any_element()
        };
        // The tabs get their final width at once, because resizing a terminal
        // makes its program draw everything again. Only the sidebar slides.
        let shown = motion::toggle("sidebar", self.sidebar_open, window, cx);
        // Not for a screen reader: what is reused from the last frame is missing in what it reads.
        let whole = StyleRefinement::default().size_full();
        let sidebar = gpui_kit::base::cached_unless_a11y(self.sidebar.clone().into(), whole, window);
        let sliding = |sidebar| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(self.sidebar_width)
                .left(self.sidebar_width * (shown - 1.))
                .child(sidebar)
        };
        let (inside, over) = match (self.sidebar_open, shown < 1.) {
            (true, false) => (Some(sidebar), None),
            (true, true) => (
                Some(
                    div().relative().size_full().overflow_hidden().child(sliding(sidebar)).into_any_element(),
                ),
                None,
            ),
            (false, _) => {
                let over = sliding(sidebar).border_r_1().border_color(cx.theme().border);
                (None, (shown > 0.).then_some(over))
            }
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_drop(cx.listener(|_, paths: &ExternalPaths, window, cx| {
                let paths = paths.paths().to_vec();
                project_dialog::open(paths, window, cx);
            }))
            .child(TitleBar::new().bg(cx.theme().title_bar).child(self.render_title(
                title,
                project.as_deref(),
                cx,
            )))
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .flex_1()
                    .min_h_0()
                    .child(
                        h_resizable("window")
                            .with_state(&self.split)
                            .child(
                                resizable_panel()
                                    .size(self.sidebar_width)
                                    .size_range(SIDEBAR_RANGE)
                                    .visible(self.sidebar_open)
                                    .children(inside),
                            )
                            .child(resizable_panel().child(center))
                            .on_resize(cx.listener(|this, state: &Entity<ResizableState>, _, cx| {
                                if let Some(width) = state.read(cx).sizes().first() {
                                    this.sidebar_width = *width;
                                    this.save_later(cx);
                                }
                            })),
                    )
                    .children(over),
            )
    }
}
