//! A tab with the terminal of a session.

use std::time::Duration;

use bc_proto::{Millis, Request, Session, SessionId, SessionKind, Size, Stage};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelControl, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::{Connection, Core};
use crate::flow_view::{review_button, stopped_buttons};
use crate::menus::{ShowInbox, SplitRight, session_menu};
use crate::model;
use crate::motion;
use crate::state_icon::{stage_icon, state_icon};
use crate::terminal_view::{TerminalEvent, TerminalView};
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "session";
/// Before attaching again: the core may need a moment to come back.
const RETRY: Duration = Duration::from_millis(300);

pub struct SessionPanel {
    session: SessionId,
    core: Entity<Core>,
    terminal: Entity<TerminalView>,
    focus: FocusHandle,
    /// The run of the session (its start) that the terminal shows, or that it
    /// failed to attach to.
    attached: Option<Millis>,
    /// Why there is no screen, and the connection in which it failed.
    error: Option<(SharedString, usize)>,
    /// Attaching, or waiting to do it again.
    pending: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl SessionPanel {
    pub fn new(session: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let terminal = cx.new(|cx| TerminalView::new(focus.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&core, |this, _, cx| {
                this.attach_if_needed(cx);
                cx.notify();
            }),
            cx.subscribe(&terminal, |this, _, event, cx| match event {
                TerminalEvent::Measured => this.attach_if_needed(cx),
                TerminalEvent::Lost => this.attach_later(cx),
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        Self {
            session,
            core,
            terminal,
            focus,
            attached: None,
            error: None,
            pending: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session
    }

    pub fn session<'a>(&self, cx: &'a App) -> Option<&'a Session> {
        self.core.read(cx).snapshot.session(&self.session)
    }

    #[cfg(test)]
    pub fn view<'a>(&self, cx: &'a App) -> &'a TerminalView {
        self.terminal.read(cx)
    }

    /// The size of the terminal, for sessions that will be seen next to it.
    pub fn size(&self, cx: &App) -> Option<Size> {
        self.terminal.read(cx).size().map(|s| Size {
            cols: s.cols,
            rows: s.rows,
            cell_width: s.cell_width,
            cell_height: s.cell_height,
        })
    }

    /// Attaches when the terminal can show a run of the session that it does
    /// not show yet.
    fn attach_if_needed(&mut self, cx: &mut Context<Self>) {
        let core = self.core.read(cx);
        let Some(size) = self.terminal.read(cx).size() else { return };
        let Some(run) = core.snapshot.session(&self.session).map(|s| s.started_at) else { return };
        let epoch = core.epoch;
        let failed_before = self.error.as_ref().is_some_and(|(_, failed)| *failed != epoch);
        if !core.is_connected() || self.pending.is_some() || (self.attached == Some(run) && !failed_before) {
            return;
        }
        let (tx, events) = async_channel::unbounded();
        let (link, session) = (core.link(), self.session.clone());
        let screen = cx.background_spawn(async move { link.attach(&session, size, tx) });
        self.pending = Some(cx.spawn(async move |this, cx| {
            let screen = screen.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                this.attached = Some(run);
                match screen {
                    Ok(screen) => {
                        this.error = None;
                        this.terminal.update(cx, |t, cx| t.set_screen(screen, events, cx));
                    }
                    Err(e) => this.error = Some((format!("{e:#}").into(), epoch)),
                }
                // The session may have started again meanwhile.
                this.attach_if_needed(cx);
                cx.notify();
            });
        }));
    }

    /// The connection was lost: the last screen stays until there is another.
    fn attach_later(&mut self, cx: &mut Context<Self>) {
        self.attached = None;
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY).await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                this.attach_if_needed(cx);
            });
        }));
        cx.notify();
    }

    pub fn resume(&self, window: &mut Window, cx: &mut App) {
        let size = self.size(cx).unwrap_or_default();
        Core::send(Request::Resume { session: self.session.clone(), size }, window, cx);
    }

    /// What the session has used, under its terminal.
    fn render_usage(&self, session: &Session, cx: &App) -> impl IntoElement + use<> {
        let spent = crate::model::usage::line(&session.usage);
        h_flex()
            .id("session-usage")
            .test_support()
            .flex_shrink_0()
            .h_6()
            .px_3()
            .justify_end()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(format!("Usage · {spent}"))
    }

    /// The bar under the terminal of a session that is not running, or whose
    /// core is gone.
    fn render_status(&self, session: &Session, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = h_flex()
            .flex_shrink_0()
            .h_10()
            .px_3()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        let asked =
            self.core.read(cx).snapshot.questions.iter().find(|q| q.session.as_ref() == Some(&session.id));
        if let Some(question) = asked.filter(|_| session.running() && self.core.read(cx).is_connected()) {
            let text = model::plain(question.text.trim().lines().next().unwrap_or_default());
            let bar = bar
                .child(Icon::new(IconName::CircleQuestionMark).small().text_color(cx.theme().warning))
                .child(div().flex_1().min_w_0().truncate().text_color(cx.theme().foreground).child(text))
                .child(
                    Button::new("answer-question")
                        .small()
                        .primary()
                        .label("Answer")
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowInbox), cx)),
                );
            return Some(motion::fade_in("asked", bar, cx).into_any_element());
        }
        let flow = self.core.read(cx).snapshot.session_flow(&session.id);
        let flow = flow.filter(|f| f.needs_user() && session.running() && self.core.read(cx).is_connected());
        if let Some(flow) = flow {
            let actions = match flow.stage {
                Stage::Approval => vec![review_button(flow, "bar")],
                _ => stopped_buttons(flow, "bar", cx).into(),
            };
            let text = model::flow::stage_sentence(flow);
            let bar = bar
                .child(stage_icon(flow.stage, cx))
                .child(div().flex_1().min_w_0().truncate().text_color(cx.theme().foreground).child(text))
                .children(actions);
            let name = SharedString::from(format!("{:?}", flow.stage));
            return Some(motion::fade_in(name, bar, cx).into_any_element());
        }
        if session.running() {
            let Connection::Lost(_) = &self.core.read(cx).connection else { return None };
            let bar = bar.child("Disconnected. Reconnecting…");
            return Some(motion::fade_in("lost", bar, cx).into_any_element());
        }
        let resume = match session.kind {
            SessionKind::Claude => "Resume",
            SessionKind::Shell => "Run again",
        };
        let bar = bar
            .child(state_icon(session, None, cx))
            .child(div().flex_1().min_w_0().truncate().child(model::state(session).describe()))
            .child(Button::new("close").ghost().small().label("Close").on_click(cx.listener(
                |_, _, window, cx| {
                    let panel = cx.entity_id().into();
                    Workspace::defer(window, cx, move |w, window, cx| w.close(panel, window, cx));
                },
            )))
            .child(Button::new("resume").small().label(resume).on_click(cx.listener(
                |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.resume(window, cx);
                },
            )));
        Some(motion::fade_in("ended", bar, cx).into_any_element())
    }
}

impl BasePanel for SessionPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState {
            info: PanelInfo::panel(json!({ "session": self.session })),
            ..PanelState::new(PANEL_NAME)
        }
    }
}

impl Panel for SessionPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session(cx).cloned();
        let id = self.session.clone();
        let label = session.as_ref().map_or_else(String::new, model::label);
        let core = self.core.read(cx);
        let stage = session
            .as_ref()
            .zip(core.snapshot.session_flow(&self.session))
            .and_then(|(session, flow)| model::flow::shown_stage(session, Some(flow)))
            .map(model::flow::stage);
        let icon = session.as_ref().map(|s| state_icon(s, core.snapshot.session_flow(&s.id), cx));
        h_flex()
            .id(SharedString::from(format!("tab-{}", self.session)))
            .gap_2()
            .max_w_56()
            .children(icon)
            .child(div().min_w_0().truncate().text_sm().child(label))
            .children(stage.map(|stage| {
                div().flex_shrink_0().text_xs().text_color(cx.theme().muted_foreground).child(stage)
            }))
            .context_menu(move |menu, _, cx| session_menu(menu, &id, cx))
    }

    fn zoom_control(&self, _: &App) -> Option<PanelControl> {
        Some(PanelControl::Menu)
    }

    fn toolbar_buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<Vec<Button>> {
        let split = Button::new("split")
            .icon(gpui_kit::component::IconName::PanelRight)
            .tooltip_with_action("New shell on the right", &SplitRight, None)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(SplitRight), cx));
        Some(vec![split])
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        session_menu(menu, &self.session, cx)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for SessionPanel {}

impl Focusable for SessionPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SessionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session(cx).cloned();
        let blank = self.terminal.read(cx).terminal.is_blank();
        let note = match &self.error {
            Some(_) if blank && session.as_ref().is_some_and(|s| !s.running()) => {
                Some("The last screen of this session was not kept".into())
            }
            Some((error, _)) if blank => Some(error.clone()),
            _ if blank && self.pending.is_some() => Some("Connecting…".into()),
            _ => None,
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(div().relative().flex_1().min_h_0().p_2().child(self.terminal.clone()).children(note.map(
                |note: SharedString| {
                    let text = h_flex()
                        .absolute()
                        .inset_0()
                        .p_6()
                        .justify_center()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(note.clone());
                    // Connecting is usually too quick to read it.
                    motion::fade_in_late(note, text)
                },
            )))
            .children(session.as_ref().map(|s| self.render_usage(s, cx)))
            .children(session.and_then(|s| self.render_status(&s, cx)))
    }
}
