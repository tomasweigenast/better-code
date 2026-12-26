//! What the checks of some work found.

use std::collections::HashSet;

use bc_proto::{AgentId, Check, FlowId, Note, NoteKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::flow_view::{boxed, button, check_agent, go_to_agent};
use crate::model::{self, flow};
use crate::motion;
use crate::prose::prose;
use crate::state_icon::check_icon;

/// A check, with the agent that did it if there is still one.
type Shown = (Check, Option<AgentId>);

pub struct ChecksView {
    flow: FlowId,
    core: Entity<Core>,
    /// The findings that show everything they have, by the id of their note.
    open: HashSet<i64>,
    /// What it shows, as the core had it last. It is drawn again only when this changes.
    shown: Vec<Shown>,
    _subscription: Subscription,
}

/// The checks of a flow, as the core has them now.
fn read(flow: &FlowId, core: &Entity<Core>, cx: &App) -> Vec<Shown> {
    let snapshot = &core.read(cx).snapshot;
    let checks = snapshot.flow(flow).map(|flow| flow.checks.as_slice()).unwrap_or_default();
    checks.iter().map(|check| (check.clone(), check_agent(check, cx))).collect()
}

impl ChecksView {
    pub fn new(flow: FlowId, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let shown = read(&flow, &core, cx);
        // A change of other things does not draw the checks, nor the panel that has them.
        let _subscription = cx.observe(&core, |this, _, cx| {
            let shown = read(&this.flow, &this.core, cx);
            if shown != this.shown {
                this.shown = shown;
                cx.notify();
            }
        });
        Self { flow, core, open: HashSet::new(), shown, _subscription }
    }

    fn render_check(&self, check: &Check, agent: Option<AgentId>, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let summary = check.summary.as_deref().filter(|text| !text.trim().is_empty()).map(|text| {
            let name = SharedString::from(format!("check-summary-{}", check.name));
            div().pl_6().text_sm().text_color(muted).child(prose(name, text.to_owned()))
        });
        let findings: Vec<_> =
            flow::sorted_findings(check).into_iter().map(|note| self.render_finding(note, cx)).collect();
        v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .min_h_6()
                    .text_sm()
                    .child(check_icon(check, cx))
                    .child(div().font_weight(FontWeight::MEDIUM).child(check.name.clone()))
                    .child(div().flex_1().text_color(muted).child(flow::check_state(check.state)))
                    .children(agent.map(|agent| {
                        button("transcript", &check.name, "See what it did")
                            .xsmall()
                            .ghost()
                            .on_click(go_to_agent(agent))
                    })),
            )
            .children(summary)
            .children((!findings.is_empty()).then(|| v_flex().pt_1().gap_0p5().children(findings)))
            .children(not_done("unread", "Did not look at", check, &check.unread, cx))
            .children(not_done("denied", "Was not allowed to do", check, &check.denied, cx))
            .into_any_element()
    }

    /// A finding, which opens if it has more to say than its title.
    fn render_finding(&self, note: &Note, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (icon, color, kind) = match note.kind {
            NoteKind::Risk => (IconName::TriangleAlert, theme.danger, "Risk"),
            NoteKind::ResultFail => (IconName::CircleX, theme.danger, "Failed"),
            NoteKind::ResultOk => (IconName::CircleCheck, theme.success, "Passed"),
            NoteKind::Handoff => (IconName::MessageCircle, theme.info, "To know"),
            NoteKind::Info => (IconName::Info, theme.muted_foreground, "Note"),
            NoteKind::Nit => (IconName::MessageCircle, theme.muted_foreground, "Detail"),
        };
        let (id, more) = (note.id, !note.body.trim().is_empty());
        let open = more && self.open.contains(&id);
        let title = model::plain(&note.title);
        let line = h_flex()
            .id(("finding", id as u64))
            .test_support()
            .items_start()
            .gap_2()
            .px_1()
            .py_0p5()
            .ml_5()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .text_sm()
            .child(Icon::new(icon).small().flex_shrink_0().text_color(color).mt(rems(0.2)))
            .child(div().flex_shrink_0().text_color(color).child(kind))
            .child(div().flex_1().min_w_0().child(title.clone()))
            .when(more, |line| {
                let chevron = if open { IconName::ChevronDown } else { IconName::ChevronRight };
                line.role(Role::Button)
                    .aria_label(format!("{kind}: {title}"))
                    .aria_expanded(open)
                    .tab_index(0)
                    .focus_visible(|s| s.border_color(theme.ring))
                    .hover(|s| s.bg(theme.list_hover))
                    .child(Icon::new(chevron).xsmall().text_color(theme.muted_foreground).mt(rems(0.25)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.open.remove(&id) {
                            this.open.insert(id);
                        }
                        cx.notify();
                    }))
            });
        let body = open.then(|| {
            let text =
                div().ml_12().pb_2().text_sm().child(prose(("finding-body", id as u64), note.body.clone()));
            motion::fade_in(("finding-open", id as u64), text, cx)
        });
        v_flex().child(line).children(body).into_any_element()
    }
}

/// What makes a check worth less than it seems.
fn not_done(
    id: &'static str,
    title: &'static str,
    check: &Check,
    what: &[String],
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let text = format!("{title}: {}", flow::some(what, 5));
    (!what.is_empty()).then(|| {
        h_flex()
            .id(SharedString::from(format!("{id}-{}", check.name)))
            .test_support()
            .aria_label(text.clone())
            .items_start()
            .gap_2()
            .pl_6()
            .text_sm()
            .child(Icon::new(IconName::EyeOff).small().text_color(cx.theme().warning).mt(rems(0.2)))
            .child(div().flex_1().min_w_0().child(text))
    })
}

impl Render for ChecksView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.shown.clone();
        boxed(cx).children(
            shown
                .iter()
                .map(|(check, agent)| self.render_check(check, agent.clone(), cx))
                .collect::<Vec<_>>(),
        )
    }
}
