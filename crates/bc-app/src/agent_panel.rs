//! A tab with what a headless agent does.

use std::collections::HashSet;
use std::time::Duration;

use bc_proto::{Agent, AgentId, AgentStatus, AgentUpdate, Request, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::Core;
use crate::flow_view::go_to_owner;
use crate::menus::{agent_menu, end_agent_item, hand_over_menu};
use crate::model;
use crate::motion;
use crate::prose::prose;
use crate::state_icon::agent_icon;
use crate::transcript::{Effect, Item, Tool, Transcript, stop_request};
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "agent";
/// Before asking again for a transcript that was cut.
const RETRY: Duration = Duration::from_secs(1);
/// What is painted beyond the edges, so that scrolling does not show gaps.
const OVERDRAW: Pixels = px(400.);

pub struct AgentPanel {
    agent: AgentId,
    /// As it was, if it is part of another panel, which has its own header and
    /// may also show agents that are no longer in the state.
    inside: Option<Agent>,
    core: Entity<Core>,
    focus: FocusHandle,
    transcript: Transcript,
    /// The pieces that show everything they have.
    open: HashSet<usize>,
    /// What it answered, once its work is over.
    answer: Option<SharedString>,
    list: ListState,
    /// Reading the transcript, or waiting to do it again.
    watching: Option<Task<()>>,
    /// Whether the transcript is all there.
    complete: bool,
    _subscriptions: Vec<Subscription>,
}

impl AgentPanel {
    pub fn new(agent: AgentId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::with(agent, None, cx);
        let focus = this.focus.clone();
        this._subscriptions.push(cx.on_focus_in(&focus, window, |_, window, cx| {
            let panel = cx.entity_id().into();
            Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
        }));
        this
    }

    /// Only what it did, to be shown inside of another panel.
    pub fn inside(agent: Agent, cx: &mut Context<Self>) -> Self {
        Self::with(agent.id.clone(), Some(agent), cx)
    }

    fn with(agent: AgentId, inside: Option<Agent>, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let subscriptions = vec![cx.observe(&core, |this, _, cx| {
            this.watch(cx);
            cx.notify();
        })];
        let list = ListState::new(0, ListAlignment::Top, OVERDRAW);
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            agent,
            inside,
            core,
            focus: cx.focus_handle(),
            transcript: Transcript::default(),
            open: HashSet::new(),
            answer: None,
            list,
            watching: None,
            complete: false,
            _subscriptions: subscriptions,
        };
        this.watch(cx);
        this
    }

    pub fn agent_id(&self) -> &AgentId {
        &self.agent
    }

    pub fn agent<'a>(&self, cx: &'a App) -> Option<&'a Agent> {
        self.core.read(cx).snapshot.agent(&self.agent)
    }

    fn shown(&self, cx: &App) -> Option<Agent> {
        self.agent(cx).or(self.inside.as_ref()).cloned()
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let core = self.core.read(cx);
        let known = self.inside.is_some() || core.snapshot.agent(&self.agent).is_some();
        if self.complete || self.watching.is_some() || !core.is_connected() || !known {
            return;
        }
        let (tx, updates) = async_channel::unbounded();
        core.link().watch_agent(&self.agent, tx);
        self.watching = Some(cx.spawn(async move |this, cx| {
            // It comes from the start every time.
            let mut fresh = true;
            while let Ok(update) = updates.recv().await {
                let more = std::iter::from_fn(|| updates.try_recv().ok());
                let all: Vec<_> = std::iter::once(update).chain(more).collect();
                let shown = this.update(cx, |this, cx| {
                    if std::mem::take(&mut fresh) {
                        this.clear();
                    }
                    all.into_iter().for_each(|update| this.receive(update));
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
            cx.background_executor().timer(RETRY).await;
            let _ = this.update(cx, |this, cx| {
                this.watching = None;
                this.watch(cx);
            });
        }));
    }

    fn clear(&mut self) {
        self.transcript = Transcript::default();
        self.open.clear();
        self.list.reset(0);
    }

    fn receive(&mut self, update: AgentUpdate) {
        match update {
            AgentUpdate::Entries(entries) => {
                for entry in entries {
                    match self.transcript.add(entry) {
                        Effect::Added => {
                            let last = self.list.item_count();
                            self.list.splice(last..last, 1);
                        }
                        Effect::Changed(ix) => self.list.remeasure_items(ix..ix + 1),
                    }
                }
            }
            AgentUpdate::End { answer, .. } => {
                self.complete = true;
                // Most agents end with the answer: once is enough.
                self.answer = answer.filter(|a| !self.transcript.ends_with(a)).map(Into::into);
            }
        }
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.open.remove(&ix) {
            self.open.insert(ix);
        }
        self.list.remeasure_items(ix..ix + 1);
        cx.notify();
    }

    fn render_header(&self, agent: &Agent, cx: &App) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let end = agent.ended_at.unwrap_or_else(now);
        let took = model::ago(end, agent.started_at);
        let spent = crate::model::usage::line(&agent.usage);
        let facts = [model::worker(agent), agent.role.clone(), took, spent].join(" · ");
        let id = agent.id.clone();
        h_flex()
            .flex_shrink_0()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(agent_icon(agent, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(agent.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} · {facts}", model::agent_state(agent))),
                    ),
            )
            .children(go_to_owner("agent-owner", agent.session.as_ref(), agent.plan.as_ref(), cx))
            .when(agent.active(), |row| {
                let (switch, stop) = (id.clone(), id.clone());
                row.child(
                    Button::new("agent-switch")
                        .small()
                        .label("Hand over to")
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, window, cx| hand_over_menu(menu, &switch, window, cx)),
                )
                .child(Button::new("agent-stop").small().label("Stop").on_click(
                    move |_, window, cx| {
                        Core::send(Request::StopAgent { agent: stop.clone() }, window, cx);
                    },
                ))
            })
    }

    fn render_problem(&self, agent: &Agent, cx: &App) -> Option<impl IntoElement + use<>> {
        let problem = model::agent_problem(agent)?;
        let theme = cx.theme();
        let (icon, color) = match agent.status {
            AgentStatus::Failed { .. } => (IconName::CircleX, theme.danger),
            _ => (IconName::TriangleAlert, theme.warning),
        };
        let bar = h_flex()
            .flex_shrink_0()
            .items_start()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(color.opacity(0.08))
            .text_sm()
            .child(Icon::new(icon).small().text_color(color).mt(rems(0.2)))
            .child(div().flex_1().min_w_0().child(problem));
        Some(motion::fade_in("problem", bar, cx))
    }

    /// What it left running in the background, and how to stop it.
    fn render_background(&self, agent: &Agent, cx: &App) -> Option<impl IntoElement + use<>> {
        if agent.background.is_empty() || !agent.active() {
            return None;
        }
        let theme = cx.theme();
        let rows = agent.background.iter().enumerate().map(|(ix, command)| {
            let stop = command.tool.clone().map(|tool| {
                let id = agent.id.clone();
                Button::new(SharedString::from(format!("stop-background-{ix}")))
                    .xsmall()
                    .outline()
                    .label("Stop command")
                    .on_click(move |_, window, cx| Core::send(stop_request(&id, &tool), window, cx))
            });
            h_flex()
                .id(("background", ix))
                .test_support()
                .aria_label(command.command.clone())
                .gap_2()
                .child(Icon::new(IconName::SquareTerminal).small().flex_shrink_0().text_color(theme.info))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(command.command.split_whitespace().collect::<Vec<_>>().join(" ")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("running for {}", model::ago(now(), command.since))),
                )
                .children(stop)
        });
        let title = match agent.waits {
            true => "It ended its turn, and goes on when this ends",
            false => "In the background",
        };
        let view = v_flex()
            .flex_shrink_0()
            .gap_1()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.info.opacity(0.06))
            .child(div().text_xs().text_color(theme.muted_foreground).child(title))
            .children(rows);
        Some(motion::fade_in("background", view, cx))
    }

    fn render_item(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(item) = self.transcript.items().get(ix) else { return div().into_any_element() };
        let item = match item {
            Item::Phase(text) => h_flex()
                .gap_3()
                .pt_3()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(text.clone())
                .child(div().flex_1().h_px().bg(theme.border))
                .into_any_element(),
            Item::Note(text) => div().text_sm().text_color(muted).child(text.clone()).into_any_element(),
            Item::Text(text) => div().text_sm().child(prose(("text", ix), text.clone())).into_any_element(),
            Item::Output(text) => block(text, cx).into_any_element(),
            Item::Brief { role, text } => {
                let body = self.open.contains(&ix).then(|| {
                    div().pl_6().pt_1().text_sm().child(prose(("brief", ix), text.clone())).into_any_element()
                });
                let summary = text.trim().lines().next().unwrap_or_default().to_owned();
                let label = format!("Asked to {role}");
                self.render_line(ix, IconName::MessageCircle, muted, label, summary, body, cx)
            }
            Item::Tool(tool) => self.render_tool(ix, tool, cx),
        };
        let first = ix == 0;
        div().px_4().pb_3().max_w(rems(64.)).when(first, |row| row.pt_4()).child(item).into_any_element()
    }

    fn render_tool(&self, ix: usize, tool: &Tool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let running = tool.output.is_none() && !self.complete;
        let (icon, color) = match (tool.failed, running) {
            (true, _) => (IconName::CircleX, theme.danger),
            (_, true) => (IconName::LoaderCircle, theme.info),
            _ => (IconName::Check, theme.muted_foreground),
        };
        let body = self.open.contains(&ix).then(|| {
            // Usually the command, of which the summary is only the start.
            let input = Some(tool.input.trim()).filter(|input| !input.is_empty());
            v_flex()
                .pl_6()
                .pt_1()
                .gap_2()
                .children(input.map(|input| block(input, cx)))
                .children(tool.output.as_deref().filter(|o| !o.is_empty()).map(|output| block(output, cx)))
                .into_any_element()
        });
        let line = self.render_line(ix, icon, color, tool.name.clone(), tool.summary.clone(), body, cx);
        // Only while its command runs: the Bash tool of Claude Code, which the core can find.
        let agent = self.agent(cx);
        let backend = agent.map(|agent| agent.backend.clone()).unwrap_or_default();
        // A stalled one was stopped, with its commands.
        let at_work = !self.complete && agent.is_some_and(|agent| agent.status == AgentStatus::Running);
        let stop = tool.stoppable(&backend, at_work).then(|| {
            let (agent, call) = (self.agent_id().clone(), tool.id.clone());
            Button::new(("stop-command", ix))
                .ghost()
                .xsmall()
                .label("Stop command")
                .on_click(move |_, window, cx| Core::send(stop_request(&agent, &call), window, cx))
        });
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(div().flex_1().min_w_0().child(line))
            .children(stop)
            .into_any_element()
    }

    /// One line that opens to show the rest.
    #[allow(clippy::too_many_arguments)]
    fn render_line(
        &self,
        ix: usize,
        icon: IconName,
        color: Hsla,
        label: String,
        summary: String,
        body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let open = body.is_some();
        let line = h_flex()
            .id(SharedString::from(format!("line-{ix}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{label} {summary}"))
            .aria_expanded(open)
            .tab_index(0)
            .gap_2()
            .px_1()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .hover(|s| s.bg(theme.list_hover))
            .text_sm()
            .child(Icon::new(icon).small().flex_shrink_0().text_color(color))
            .child(div().flex_shrink_0().child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(summary),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, cx)));
        v_flex().child(line).children(body).into_any_element()
    }

    fn render_answer(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let answer = self.answer.clone()?;
        let theme = cx.theme();
        let view = v_flex()
            .flex_shrink_0()
            .max_h(relative(0.5))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .px_4()
                    .pt_3()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child("Answer"),
            )
            .child(
                div()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .px_4()
                    .pt_1()
                    .pb_3()
                    .text_sm()
                    .child(prose("answer", answer)),
            );
        Some(motion::fade_in("answered", view, cx))
    }
}

/// Text as a program wrote it.
fn block(text: &str, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    div()
        .px_2()
        .py_1()
        .rounded(theme.radius)
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .child(text.trim_end().to_owned())
}

impl BasePanel for AgentPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState { info: PanelInfo::panel(json!({ "agent": self.agent })), ..PanelState::new(PANEL_NAME) }
    }
}

impl Panel for AgentPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.agent(cx).cloned();
        let id = self.agent.clone();
        h_flex()
            .id(SharedString::from(format!("tab-{id}")))
            .gap_2()
            .max_w_56()
            .children(agent.as_ref().map(|agent| agent_icon(agent, cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .children(agent.map(|a| format!("{}: {}", a.role, a.title))),
            )
            .context_menu(move |menu, window, cx| agent_menu(menu, &id, window, cx))
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        match self.agent(cx) {
            Some(agent) => menu.item(end_agent_item(agent)),
            None => menu,
        }
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for AgentPanel {}

impl Focusable for AgentPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.shown(cx);
        let view = v_flex().size_full().track_focus(&self.focus).bg(cx.theme().background);
        let Some(agent) = agent else { return view };
        let nothing = self.transcript.items().is_empty().then(|| {
            let text = if self.complete { "It did nothing" } else { "Nothing yet" };
            let text = h_flex()
                .absolute()
                .inset_0()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text);
            motion::fade_in_late("nothing", text)
        });
        let items =
            list(self.list.clone(), cx.processor(|this, ix, _, cx| this.render_item(ix, cx))).size_full();
        view.children(self.inside.is_none().then(|| self.render_header(&agent, cx)))
            .children(self.render_problem(&agent, cx))
            .children(self.render_background(&agent, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(items)
                    .vertical_scrollbar(&self.list)
                    .children(nothing),
            )
            .children(self.render_answer(cx))
    }
}
