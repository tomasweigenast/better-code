//! A tab with the tasks of a project: the ones that sessions do now, and the
//! ones that wait for them.

use std::time::Duration;

use bc_proto::{Flow, ProjectId, Request, SessionId, Task, TaskId, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::{Core, show_error};
use crate::flow_view::{approval_buttons, button, checks_buttons, checks_row, go_to};
use crate::menus::{
    MoveTaskDown, MoveTaskUp, RemoveTask, TASK_CONTEXT, delete_task, flow_menu, start_menu, taker_menu,
    task_menu,
};
use crate::model;
use crate::motion::{self, Rows};
use crate::names;
use crate::state_icon::{stage_icon, state_icon};
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "tasks";

pub struct TasksPanel {
    project: ProjectId,
    core: Entity<Core>,
    focus: FocusHandle,
    flows: Rows<Flow>,
    tasks: Rows<Task>,
    /// Whether the rows were ever filled: what is there from the start does
    /// not move.
    filled: bool,
    text: Entity<TextareaState>,
    /// Who takes the task that is being written.
    taker: Option<SessionId>,
    adding: bool,
    editing: Option<Editing>,
    _subscriptions: Vec<Subscription>,
}

struct Editing {
    task: TaskId,
    text: Entity<TextareaState>,
    saving: bool,
    _subscription: Subscription,
}

/// A task on its way to another place.
#[derive(Clone)]
struct Dragged {
    task: TaskId,
    title: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .max_w_80()
            .truncate()
            .px_3()
            .py_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.drag_border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .child(self.title.clone())
    }
}

fn submits(event: &InputEvent) -> bool {
    matches!(event, InputEvent::PressEnter { secondary: true, .. })
}

impl TasksPanel {
    pub fn new(project: ProjectId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let text =
            cx.new(|cx| TextareaState::new(window, cx).placeholder("What should be done?").auto_grow(2, 10));
        let subscriptions = vec![
            cx.observe(&core, |this, core, cx| {
                let snapshot = &core.read(cx).snapshot;
                // One that ended takes nothing.
                this.taker = this.taker.take().filter(|id| snapshot.session(id).is_some_and(|s| s.running()));
                cx.notify();
            }),
            cx.subscribe_in(&text, window, |this, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                event if submits(event) => this.add(window, cx),
                _ => {}
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        Self {
            project,
            core,
            focus,
            flows: Rows::default(),
            tasks: Rows::default(),
            filled: false,
            text,
            taker: None,
            adding: false,
            editing: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn project_id(&self) -> ProjectId {
        self.project
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().trim().to_owned();
        if self.adding || text.is_empty() {
            return;
        }
        self.adding = true;
        let request = Request::AddTask { project: self.project, text, session: self.taker.clone() };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when the tab was closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.adding = false;
                match reply {
                    Ok(_) => this.text.update(cx, |text, cx| text.set_value("", window, cx)),
                    Err(e) => show_error(&e, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn edit(&mut self, task: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.core.read(cx).snapshot.tasks.iter().find(|t| t.id == task) else { return };
        let old = old.text.clone();
        let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 16).default_value(old));
        text.update(cx, |text, cx| text.focus(window, cx));
        let subscription = cx.subscribe_in(&text, window, |this, _, event, window, cx| match event {
            InputEvent::Change => cx.notify(),
            event if submits(event) => this.save(window, cx),
            _ => {}
        });
        self.editing = Some(Editing { task, text, saving: false, _subscription: subscription });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_mut().filter(|editing| !editing.saving) else { return };
        let (id, text) = (editing.task, editing.text.read(cx).value().trim().to_owned());
        let snapshot = &self.core.read(cx).snapshot;
        let Some(task) = snapshot.tasks.iter().find(|t| t.id == id).filter(|_| !text.is_empty()) else {
            return;
        };
        if task.text == text {
            return self.stop_editing(window, cx);
        }
        editing.saving = true;
        let reply = Core::request(Request::UpdateTask { task: id, text, session: task.session.clone() }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when the tab was closed.
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(editing) = this.editing.as_mut().filter(|editing| editing.task == id) else {
                    return;
                };
                editing.saving = false;
                match reply {
                    Ok(_) => this.stop_editing(window, cx),
                    Err(e) => show_error(&e, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn drop_on(&mut self, dragged: TaskId, on: TaskId, window: &mut Window, cx: &mut Context<Self>) {
        let tasks: Vec<_> = self.core.read(cx).snapshot.tasks(self.project).cloned().collect();
        if let Some((to, _)) = model::flow::drop_at(&tasks, dragged, on) {
            Core::send(Request::MoveTask { task: dragged, to }, window, cx);
        }
    }

    fn step(&mut self, task: TaskId, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let tasks: Vec<_> = self.core.read(cx).snapshot.tasks(self.project).cloned().collect();
        if let Some(to) = model::flow::step(&tasks, task, down) {
            Core::send(Request::MoveTask { task, to }, window, cx);
        }
    }

    fn render_flow(&self, flow: &Flow, leaving: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let snapshot = &self.core.read(cx).snapshot;
        let session = snapshot.session(&flow.id);
        let (id, menu_id) = (flow.id.clone(), flow.id.clone());
        let label = session.map_or_else(String::new, model::label);
        let mut facts = vec![model::flow::stage_sentence(flow)];
        facts.extend(model::flow::round(flow));
        facts.push(model::ago(now(), flow.since));
        let doing = session.filter(|s| !model::flow::leads(flow.stage) && s.needs_user());
        let icon = match doing {
            Some(session) => state_icon(session, Some(flow), cx),
            None => stage_icon(flow.stage, cx).into_any_element(),
        };
        let actions = match flow.stage {
            bc_proto::Stage::Approval => approval_buttons(flow, &id, cx),
            bc_proto::Stage::Stopped | bc_proto::Stage::AskChecks => checks_buttons(flow, &id, cx),
            _ => vec![],
        };
        let actions = actions.into_iter().map(|b| if leaving { b.disabled(true) } else { b });
        h_flex()
            .id(SharedString::from(format!("flow-{id}")))
            .test_support()
            .aria_label(format!("{label}, {}", facts[0]))
            .items_start()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(div().mt(rems(0.2)).flex_shrink_0().child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(model::flow::title(flow)),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(names::stand_out(
                        format!("{label} · {}", facts.join(" · ")),
                        &names::of_changes(&flow.repos),
                        cx,
                    )))
                    .children(checks_row(flow, &id, cx).map(|row| row.pt_1().ml_neg_1())),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .children(actions)
                    .child(button("open", &id, "Go to session").ghost().on_click(go_to(id.clone())))
                    .child(
                        Button::new(SharedString::from(format!("flow-menu-{id}")))
                            .ghost()
                            .small()
                            .icon(IconName::Ellipsis)
                            .tooltip("More")
                            .dropdown_menu(move |menu, _, cx| flow_menu(menu, &menu_id, cx)),
                    ),
            )
    }

    fn render_task(
        &self,
        task: &Task,
        number: usize,
        leaving: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = task.id;
        let body = match self.editing.as_ref().filter(|editing| editing.task == id) {
            Some(editing) => self.render_editing(editing, cx).into_any_element(),
            None => self.render_text(task, cx).into_any_element(),
        };
        let edited = self.editing.as_ref().is_some_and(|editing| editing.task == id);
        let theme = cx.theme();
        let (muted, mark) = (theme.muted_foreground, theme.drag_border);
        let snapshot = &self.core.read(cx).snapshot;
        let order: Vec<_> = snapshot.tasks(self.project).cloned().collect();
        let taker = model::flow::taker(snapshot, task);
        let assigned = taker.is_some();
        let (panel, taker_task) = (cx.entity().downgrade(), task.clone());
        let dragged = Dragged { task: id, title: model::flow::task_title(task).into() };
        let name = |name: &str| SharedString::from(format!("{name}-{id}"));
        h_flex()
            .id(name("task-row"))
            .test_support()
            .items_start()
            .gap_2()
            .pl_4()
            .pr_4()
            .py_2()
            .border_t_2()
            .border_b_2()
            .border_color(transparent_black())
            .drag_over::<Dragged>(move |style, dragged, _, _| {
                match model::flow::drop_at(&order, dragged.task, id) {
                    Some((_, true)) => style.border_t_0().pt(rems(0.625)).border_color(mark),
                    Some((_, false)) => style.border_b_0().pb(rems(0.625)).border_color(mark),
                    None => style,
                }
            })
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                this.drop_on(dragged.task, id, window, cx);
            }))
            .when(!edited && !leaving, |row| {
                row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_6()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        div()
                            .id(name("grip"))
                            .cursor_grab()
                            .child(Icon::new(IconName::GripVertical).small().text_color(muted.opacity(0.7))),
                    )
                    .child(div().w_5().text_right().child(number.to_string())),
            )
            .child(div().flex_1().min_w_0().child(body))
            .when(!edited, |row| {
                row.child(
                    h_flex()
                        .flex_shrink_0()
                        .h_6()
                        .gap_1()
                        .child(
                            Button::new(name("taker"))
                                .ghost()
                                .xsmall()
                                .label(taker.unwrap_or_else(|| "Any session".into()))
                                .when(!assigned, |button| button.text_color(muted))
                                .max_w_40()
                                .dropdown_caret(true)
                                .tooltip("Who takes it")
                                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                                    let task = taker_task.clone();
                                    let chosen = task.session.clone();
                                    taker_menu(menu, task.project, chosen, cx, move |session, window, cx| {
                                        let text = task.text.clone();
                                        let request = Request::UpdateTask { task: task.id, text, session };
                                        Core::send(request, window, cx);
                                    })
                                }),
                        )
                        .child(
                            Button::new(name("task-menu"))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Ellipsis)
                                .tooltip("More")
                                .dropdown_menu_with_anchor(Anchor::TopRight, {
                                    let panel = panel.clone();
                                    move |menu, window, cx| task_menu(menu, id, panel.clone(), window, cx)
                                }),
                        ),
                )
            })
            .map(|row| match edited {
                true => row.into_any_element(),
                false => row
                    .context_menu(move |menu, window, cx| task_menu(menu, id, panel.clone(), window, cx))
                    .into_any_element(),
            })
    }

    /// The text of a task. Its keys work while it has the focus.
    fn render_text(&self, task: &Task, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = task.id;
        let (title, rest) = model::flow::title_and_rest(&task.text);
        div()
            .id(SharedString::from(format!("task-{id}")))
            .test_support()
            .role(Role::Button)
            .aria_label(model::flow::task_title(task))
            .key_context(TASK_CONTEXT)
            .tab_index(0)
            .px_1()
            .ml_neg_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .text_sm()
            .child(div().line_clamp(3).child(title))
            .children(rest.map(|rest| div().line_clamp(2).text_color(theme.muted_foreground).child(rest)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.is_keyboard() || event.click_count() == 2 {
                    this.edit(id, window, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &MoveTaskUp, window, cx| this.step(id, false, window, cx)))
            .on_action(cx.listener(move |this, _: &MoveTaskDown, window, cx| this.step(id, true, window, cx)))
            .on_action(move |_: &RemoveTask, window, cx| delete_task(id, window, cx))
    }

    fn render_editing(&self, editing: &Editing, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = editing.text.read(cx).value().trim().is_empty();
        v_flex()
            .gap_2()
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.stop_editing(window, cx)))
            .child(Textarea::new(&editing.text).aria_label("Task").disabled(editing.saving))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-task")
                            .small()
                            .primary()
                            .label("Save")
                            .loading(editing.saving)
                            .disabled(editing.saving || empty)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("cancel-task")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| this.stop_editing(window, cx))),
                    ),
            )
    }

    fn render_heading(&self, title: &'static str, count: usize, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .h_10()
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_sm()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_color(muted).child(count.to_string()))
            .child(div().flex_1())
    }

    fn render_queue_heading(&self, count: usize, cx: &App) -> impl IntoElement + use<> {
        let project = self.project;
        self.render_heading("Queue", count, cx)
            .child(
                Button::new("workflow-settings")
                    .ghost()
                    .small()
                    .icon(IconName::Workflow)
                    .label("Workflow")
                    .tooltip("What happens after a session finishes a task")
                    .on_click(move |_, window, cx| {
                        Workspace::defer(window, cx, move |w, window, cx| {
                            w.show_workflow(project, window, cx)
                        });
                    }),
            )
            .child(
                Button::new("start-next")
                    .small()
                    .icon(IconName::Play)
                    .label("Start")
                    .dropdown_caret(true)
                    .disabled(count == 0)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        start_menu(menu, project, None, cx)
                    }),
            )
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let project = self.project;
        let theme = cx.theme();
        let snapshot = &self.core.read(cx).snapshot;
        let taker = self.taker.as_ref().and_then(|id| snapshot.session(id)).map(model::label);
        let empty = self.text.read(cx).value().trim().is_empty();
        let (panel, chosen) = (cx.entity().downgrade(), self.taker.clone());
        let send = Keystroke::parse("cmd-enter").ok().map(|key| Kbd::new(key).outline());
        v_flex()
            .flex_shrink_0()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .id("new-task")
                    .test_support()
                    .child(Textarea::new(&self.text).aria_label("New task").disabled(self.adding)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("new-task-taker")
                            .ghost()
                            .small()
                            .label(taker.unwrap_or_else(|| "Any session".into()))
                            .max_w_64()
                            .dropdown_caret(true)
                            .tooltip("Who takes it")
                            .dropdown_menu(move |menu, _, cx| {
                                let panel = panel.clone();
                                taker_menu(menu, project, chosen.clone(), cx, move |session, _, cx| {
                                    // Fails when the tab was closed.
                                    let _ = panel.update(cx, |this, cx| {
                                        this.taker = session;
                                        cx.notify();
                                    });
                                })
                            }),
                    )
                    .child(div().flex_1())
                    .children(send.filter(|_| !empty))
                    .child(
                        Button::new("add-task")
                            .small()
                            .primary()
                            .label("Add task")
                            .loading(self.adding)
                            .disabled(self.adding || empty)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
    }

    /// Brings the rows up to date and says whether they still move.
    fn update_rows(&mut self, cx: &App) -> bool {
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let snapshot = &self.core.read(cx).snapshot;
        let time = if self.filled { duration } else { Duration::ZERO };
        let flows = snapshot.flows.iter().filter(|f| f.project == self.project).cloned();
        self.flows.set(flows, |flow| flow.id.clone(), now, time);
        self.tasks.set(snapshot.tasks(self.project).cloned(), |task| task.id, now, time);
        self.filled = true;
        if self.editing.as_ref().is_some_and(|e| !snapshot.tasks.iter().any(|t| t.id == e.task)) {
            self.editing = None;
        }
        self.flows.is_moving() || self.tasks.is_moving()
    }
}

fn nothing(cx: &App) -> impl IntoElement + use<> {
    let empty = Empty::new().size_full().header(
        EmptyHeader::new()
            .media(
                EmptyMedia::new().with_variant(EmptyMediaVariant::Icon).child(Icon::new(IconName::ListTodo)),
            )
            .title(EmptyTitle::new().child("No tasks yet"))
            .description(EmptyDescription::new().child(
                "Write below what should be done. A session takes the first task, other agents check \
                 what it did, and nothing is committed until you approve it. Then it takes the next one.",
            )),
    );
    motion::fade_in("empty", empty, cx)
}

impl BasePanel for TasksPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState { info: PanelInfo::panel(json!({ "tasks": self.project })), ..PanelState::new(PANEL_NAME) }
    }
}

impl Panel for TasksPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self.core.read(cx).snapshot.project(self.project).map(|p| p.name.clone());
        let project = project.unwrap_or_default();
        let title = names::stand_out(format!("Tasks · {project}"), &[&project], cx);
        h_flex()
            .gap_2()
            .max_w_56()
            .text_sm()
            .child(Icon::new(IconName::ListTodo).small().text_color(cx.theme().muted_foreground))
            .child(div().min_w_0().truncate().child(title))
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, _: &mut Context<Self>) -> PopupMenu {
        menu
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for TasksPanel {}

impl Focusable for TasksPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TasksPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.update_rows(cx) {
            window.request_animation_frame();
        }
        let (now, duration) = (cx.background_executor().now(), motion::row_duration(cx));
        let mut flows = vec![];
        for (flow, progress, leaving) in self.flows.iter(now, duration) {
            let id = SharedString::from(format!("flow-row-{}", flow.id));
            flows.push(motion::reveal(id, progress, self.render_flow(flow, leaving, cx)));
        }
        let (mut tasks, mut count) = (vec![], 0);
        for (task, progress, leaving) in self.tasks.iter(now, duration) {
            count += usize::from(!leaving);
            let row = div()
                .relative()
                .child(self.render_task(task, count.max(1), leaving, cx))
                .when(leaving, |row| row.child(div().absolute().inset_0().occlude()));
            tasks.push(motion::reveal(SharedString::from(format!("queued-{}", task.id)), progress, row));
        }
        let list = if flows.is_empty() && tasks.is_empty() {
            nothing(cx).into_any_element()
        } else {
            let active = (!flows.is_empty())
                .then(|| v_flex().child(self.render_heading("In progress", flows.len(), cx)).children(flows));
            let none = tasks.is_empty().then(|| {
                let text = "Nothing is waiting. What you add below goes here.";
                div().px_4().py_3().text_sm().text_color(cx.theme().muted_foreground).child(text)
            });
            v_flex()
                .size_full()
                .overflow_y_scrollbar()
                .children(active)
                .child(self.render_queue_heading(count, cx))
                .child(v_flex().py_1().children(tasks).children(none))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .child(div().flex_1().min_h_0().child(list))
            .child(self.render_composer(cx))
    }
}
