//! A tab with a plan: what goes after what, and beside it what the user chose
//! of it.

mod about;
mod criteria;
mod end;
mod graph;
mod stage;
mod stage_form;

use std::collections::HashMap;

use std::cell::Cell;
use std::rc::Rc;

use bc_proto::{Origin, Plan, PlanId, PlanRef, PlanStatus, Request, StageId, StageKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::Core;
use crate::flow_view::{approval_buttons, stopped_buttons};
use crate::menus::plan_menu;
use crate::model::plan::graph::Node;
use crate::names;
use crate::sizes;
use crate::state_icon::known_plan_icon;
use crate::workspace::Workspace;

use about::AboutView;
use criteria::CriteriaSheet;
use end::EndView;
use graph::{GraphView, Seen};
use stage::StageView;

pub const PANEL_NAME: &str = "plan";
/// With less, what the user chose covers the graph instead of being beside it.
const BESIDE: f32 = 48.;

/// What is shown beside the graph.
#[derive(Clone)]
enum Detail {
    /// The plan itself, and how it runs.
    About(Entity<AboutView>),
    /// The criteria of a plan that has not started.
    Criteria(Entity<CriteriaSheet>),
    Stage(StageId, Entity<StageView>),
    End(Entity<EndView>),
}

pub struct PlanPanel {
    plan: PlanId,
    core: Entity<Core>,
    /// None when the plan is not there any more.
    seen: Option<Rc<Seen>>,
    focus: FocusHandle,
    graph: Entity<GraphView>,
    detail: Option<Detail>,
    /// The stages that are being edited, which wait for the user to go back.
    edited: HashMap<StageId, Entity<StageView>>,
    /// Of the stages, by their id. The end has an empty one, like its flow.
    nodes: HashMap<StageId, FocusHandle>,
    scroll: ScrollHandle,
    /// Whether what was chosen still has to be brought into the view.
    reveal: Rc<Cell<bool>>,
    /// The criteria, while the plan has not started: what the user typed stays
    /// here even when the panel shows something else.
    criteria: Option<Entity<CriteriaSheet>>,
    _subscriptions: Vec<Subscription>,
}

impl PlanPanel {
    pub fn new(plan: PlanId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.observe(&core, |this, _, cx| this.follow(cx)),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let panel = cx.entity();
        let mut this = Self {
            graph: cx.new(|cx| GraphView::new(&panel, cx)),
            plan,
            core,
            seen: None,
            focus,
            detail: None,
            edited: HashMap::new(),
            nodes: HashMap::new(),
            scroll: ScrollHandle::new(),
            reveal: Rc::default(),
            criteria: None,
            _subscriptions: subscriptions,
        };
        this.follow(cx);
        // A plan that has not started opens on its criteria: they are approved first.
        let draft = this.plan().filter(|plan| plan.status == PlanStatus::Draft).cloned();
        if let Some(plan) = draft.filter(|plan| plan.spec.stages.iter().any(|s| s.kind == StageKind::Task)) {
            let sheet = cx.new(|cx| CriteriaSheet::new(&plan, window, cx));
            this.criteria = Some(sheet.clone());
            this.detail = Some(Detail::Criteria(sheet));
        }
        this
    }

    pub fn plan_id(&self) -> &PlanId {
        &self.plan
    }

    fn plan(&self) -> Option<&Plan> {
        self.seen.as_ref().map(|seen| &*seen.plan)
    }

    /// Looks at the state again, and is drawn again only if it shows something else.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let core = self.core.read(cx);
        let plan = core.snapshot.plan(&self.plan);
        let seen = plan.map(|plan| Seen::new(plan, self.seen.as_deref(), core));
        if self.seen.as_deref() == seen.as_ref() {
            return;
        }
        self.seen = seen.map(Rc::new);
        let stages: Vec<_> =
            self.plan().into_iter().flat_map(|plan| &plan.stages).map(|stage| stage.id.clone()).collect();
        self.nodes.retain(|id, _| id.is_empty() || stages.contains(id));
        for id in stages.into_iter().chain([StageId::new()]) {
            self.nodes.entry(id).or_insert_with(|| cx.focus_handle());
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn graph_view(&self) -> Entity<GraphView> {
        self.graph.clone()
    }

    #[cfg(test)]
    pub fn stage_view(&self) -> Option<Entity<StageView>> {
        match &self.detail {
            Some(Detail::Stage(_, view)) => Some(view.clone()),
            _ => None,
        }
    }

    /// The node that is shown beside the graph.
    fn shown(&self) -> Option<Node> {
        match self.detail.as_ref()? {
            Detail::Stage(id, _) => Some(Node::Stage(id.clone())),
            Detail::End(_) => Some(Node::End),
            Detail::About(_) | Detail::Criteria(_) => None,
        }
    }

    pub fn show_stage(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(&Node::Stage(id.to_owned()), window, cx);
    }

    fn show(&mut self, node: &Node, _: &mut Window, cx: &mut Context<Self>) {
        if self.shown().as_ref() == Some(node) {
            return;
        }
        let detail = match node {
            Node::End => {
                let plan = self.plan.clone();
                Detail::End(cx.new(|cx| EndView::new(plan, cx)))
            }
            Node::Stage(id) => {
                if self.plan().is_none_or(|plan| plan.stage(id).is_none()) {
                    return;
                }
                let work = PlanRef::stage(&self.plan, id);
                let view = self.edited.remove(id).unwrap_or_else(|| cx.new(|cx| StageView::new(work, cx)));
                Detail::Stage(id.clone(), view)
            }
        };
        self.set_detail(Some(detail), cx);
        self.reveal.set(true);
    }

    fn set_detail(&mut self, detail: Option<Detail>, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.detail, detail);
        if let Some(Detail::Stage(id, view)) = before
            && view.read(cx).is_editing()
        {
            self.edited.insert(id, view);
        }
        cx.notify();
    }

    fn close_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Back to where the user was in the graph.
        let node = match self.shown() {
            Some(Node::Stage(id)) => self.nodes.get(&id),
            Some(Node::End) => self.nodes.get(""),
            None => None,
        };
        window.focus(node.unwrap_or(&self.focus), cx);
        self.set_detail(None, cx);
    }

    /// Closes what is on top: the changes of a file, or the detail.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Detail::Stage(_, view)) = &self.detail
            && view.update(cx, |view, cx| view.close_diff(window, cx))
        {
            return;
        }
        self.close_detail(window, cx);
    }

    fn toggle_criteria(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.criteria.clone() else { return };
        if matches!(self.detail, Some(Detail::Criteria(_))) {
            return self.close_detail(window, cx);
        }
        self.set_detail(Some(Detail::Criteria(sheet)), cx);
    }

    fn toggle_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.detail, Some(Detail::About(_))) {
            return self.close_detail(window, cx);
        }
        let plan = self.plan.clone();
        let about = cx.new(|cx| AboutView::new(plan, cx));
        self.set_detail(Some(Detail::About(about)), cx);
    }

    /// The one thing that the plan needs from the user, if there is one.
    fn render_action(&self, seen: &Seen, cx: &App) -> Vec<Button> {
        let plan = &seen.plan;
        let origin = Origin::default();
        let send = |id: &'static str, label: &'static str, request: Request| {
            Button::new(id)
                .small()
                .primary()
                .label(label)
                .on_click(move |_, window, cx| Core::send(request.clone(), window, cx))
        };
        if let Some((flow, _)) = &seen.end {
            return match flow.stage {
                bc_proto::Stage::Approval => approval_buttons(flow, "end", cx),
                _ => stopped_buttons(flow, "end", cx).into(),
            };
        }
        let id = plan.id.clone();
        match plan.status {
            PlanStatus::Draft => {
                // With changes that are not saved, the criteria are saved first.
                let sheet = self.criteria.clone();
                let start = Button::new("start-plan").small().primary().label("Start").on_click(
                    move |_, window, cx| match &sheet {
                        Some(sheet) => sheet.update(cx, |sheet, cx| sheet.start(window, cx)),
                        None => {
                            let request = Request::StartPlan { origin: origin.clone(), plan: id.clone() };
                            Core::send(request, window, cx)
                        }
                    },
                );
                vec![start]
            }
            PlanStatus::Stopped => {
                vec![send("start-plan", "Continue", Request::StartPlan { origin, plan: id })]
            }
            PlanStatus::Closing if plan.failed_step().is_some() => {
                vec![send("retry-end", "Try again", Request::RetryPlan { origin, plan: id, stage: None })]
            }
            _ => vec![],
        }
    }

    fn render_header(&self, seen: &Seen, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let plan = &*seen.plan;
        let mut facts = seen.facts.clone();
        facts.extend(seen.time().map(|time| time.text()));
        facts.push(seen.spent.clone());
        let icon = known_plan_icon(plan, seen.needs_user, cx).into_any_element();
        let actions = self.render_action(seen, cx);
        let id = plan.id.clone();
        h_flex()
            .flex_shrink_0()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(plan.label().to_owned()),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(names::stand_out(
                        facts.join(" · "),
                        &names::of_plan(plan),
                        cx,
                    ))),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_2()
                    .children(actions)
                    .children(self.criteria.is_some().then(|| {
                        Button::new("plan-criteria")
                            .ghost()
                            .small()
                            .icon(IconName::ListTodo)
                            .selected(matches!(self.detail, Some(Detail::Criteria(_))))
                            .tooltip("Criteria of the stages")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_criteria(window, cx)))
                    }))
                    .child(
                        Button::new("plan-about")
                            .ghost()
                            .small()
                            .icon(IconName::SlidersHorizontal)
                            .selected(matches!(self.detail, Some(Detail::About(_))))
                            .tooltip("About this plan")
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_about(window, cx))),
                    )
                    .child(
                        Button::new("plan-menu")
                            .ghost()
                            .small()
                            .icon(IconName::Ellipsis)
                            .tooltip("More")
                            .dropdown_menu(move |menu, _, cx| plan_menu(menu, &id, cx)),
                    ),
            )
    }

    /// What the user chose, with the button that goes back to the graph.
    fn render_detail(
        &self,
        detail: &Detail,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = match detail {
            Detail::About(view) => view.clone().into_any_element(),
            Detail::Criteria(view) => view.clone().into_any_element(),
            // It says when it shows something else, so a graph that moves does not draw it again.
            Detail::Stage(_, view) => reused(view.clone().into(), window),
            Detail::End(view) => view.clone().into_any_element(),
        };
        div().id("plan-detail").test_support().relative().size_full().child(view).child(
            div().absolute().top_2().right_2().child(
                Button::new("close-detail")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("Back to the graph")
                    .on_click(cx.listener(|this, _, window, cx| this.close_detail(window, cx))),
            ),
        )
    }
}

/// A view that fills its place and is drawn again only when it says so. Not for
/// a screen reader: what is reused is missing in what it reads.
fn reused(view: AnyView, window: &Window) -> AnyElement {
    gpui_kit::base::cached_unless_a11y(view, StyleRefinement::default().size_full(), window)
}

/// The room at the right of the first line of a detail, for its close button.
const CLOSE_ROOM: f32 = 2.5;

/// The first line of what is shown beside the graph.
fn detail_header(icon: AnyElement, title: impl Into<SharedString>, about: impl IntoElement, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .flex_shrink_0()
        .items_start()
        .gap_2()
        .pl_4()
        .pr(rems(CLOSE_ROOM))
        .pt_3()
        .pb_2()
        .child(div().flex_shrink_0().mt(rems(0.2)).child(icon))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title.into()))
                .child(div().text_xs().text_color(muted).child(about)),
        )
}

/// Something that the user should know, in the color of how bad it is.
fn alert(
    id: impl Into<ElementId>,
    icon: IconName,
    color: Hsla,
    text: impl Into<SharedString>,
    names: &[&str],
    cx: &App,
) -> AnyElement {
    let text = text.into();
    h_flex()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .items_start()
        .gap_2()
        .p_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.08))
        .text_sm()
        .child(Icon::new(icon).small().text_color(color).mt(rems(0.2)))
        .child(div().flex_1().min_w_0().child(names::stand_out(text, names, cx)))
        .into_any_element()
}

impl BasePanel for PlanPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState { info: PanelInfo::panel(json!({ "plan": self.plan })), ..PanelState::new(PANEL_NAME) }
    }
}

impl Panel for PlanPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = self.plan.clone();
        let seen = self.seen.as_deref();
        h_flex()
            .id(SharedString::from(format!("tab-plan-{id}")))
            .gap_2()
            .max_w_56()
            .text_sm()
            .children(seen.map(|seen| known_plan_icon(&seen.plan, seen.needs_user, cx)))
            .child(div().min_w_0().truncate().children(seen.map(|seen| seen.plan.label().to_owned())))
            .context_menu(move |menu, _, cx| plan_menu(menu, &id, cx))
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        plan_menu(menu, &self.plan, cx)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for PlanPanel {}

impl Focusable for PlanPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PlanPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = v_flex().size_full().track_focus(&self.focus).bg(cx.theme().background).on_key_down(
            cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.detail.is_some() {
                    cx.stop_propagation();
                    this.go_back(window, cx);
                }
            }),
        );
        let Some(seen) = self.seen.clone() else { return view };
        let view = view.child(self.render_header(&seen, cx));
        let Some(detail) = self.detail.clone() else {
            return view.child(div().flex_1().min_h_0().child(reused(self.graph.clone().into(), window)));
        };
        let graph = self.graph.clone();
        let panel = cx.entity().downgrade();
        let beside = container_query(move |size, window, cx| {
            let rem = window.rem_size();
            let wide = size.width >= rems(BESIDE).to_pixels(rem);
            // Fails when the tab is closing.
            let detail =
                panel.update(cx, |this, cx| this.render_detail(&detail, window, cx).into_any_element());
            let Ok(detail) = detail else { return div().into_any_element() };
            if !wide {
                return detail;
            }
            let graph = reused(graph.clone().into(), window);
            let least = |width: f32| rems(width).to_pixels(rem)..Pixels::MAX;
            let default = rems(22.).to_pixels(rem);
            // One that was left in a wider window leaves room for the detail.
            let limits = least(16.).start..size.width - least(24.).start;
            let size = sizes::divider(sizes::PLAN_DETAIL, limits, cx).unwrap_or(default);
            h_resizable("plan-detail-split")
                .on_resize(|state, _, cx| sizes::resized(state, sizes::PLAN_DETAIL, cx))
                .child(resizable_panel().size(size).size_range(least(16.)).child(graph))
                .child(resizable_panel().size_range(least(24.)).child(detail))
                .into_any_element()
        });
        view.child(div().flex_1().min_h_0().child(beside))
    }
}
