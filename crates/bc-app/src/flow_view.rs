//! What several places show about a flow.

use bc_proto::{
    AgentId, ChangedFile, Check, ChecksDecision, FileChange, Flow, Origin, PlanRef, Request, SessionId, Stage,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};
use crate::model;
use crate::names;
use crate::prose::prose;
use crate::state_icon::check_icon;
use crate::workspace::Workspace;

/// A button of something that is repeated, named after it.
pub fn button(name: &str, id: &str, label: impl Into<SharedString>) -> Button {
    Button::new(named(name, id)).small().label(label)
}

/// The id of a part of something that is repeated.
pub fn named(name: &str, id: &str) -> SharedString {
    format!("{name}-{id}").into()
}

pub fn go_to(session: SessionId) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| {
        let id = session.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open(&id, None, window, cx));
    }
}

pub fn go_to_agent(agent: AgentId) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| {
        let id = agent.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_agent(&id, window, cx));
    }
}

pub fn go_to_stage(work: PlanRef) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, window, cx| {
        let work = work.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_plan(&work, window, cx));
    }
}

/// The button that goes to what some work is part of: its plan, or else its
/// session.
pub fn go_to_owner(
    id: impl Into<ElementId>,
    session: Option<&SessionId>,
    plan: Option<&PlanRef>,
    cx: &App,
) -> Option<Button> {
    let known = |plan: &&PlanRef| Core::global(cx).read(cx).snapshot.plan(&plan.plan).is_some();
    go_to_owner_of(id, session, plan.filter(known))
}

/// Like [`go_to_owner`], for a plan that the caller already knows is there. It
/// reads nothing of the core, so a view that draws it is not drawn again for
/// what the core changes.
pub fn go_to_owner_of(
    id: impl Into<ElementId>,
    session: Option<&SessionId>,
    plan: Option<&PlanRef>,
) -> Option<Button> {
    let button = Button::new(id).small().ghost();
    match (plan, session) {
        (Some(plan), _) => Some(button.label("Go to plan").on_click(go_to_stage(plan.clone()))),
        (None, Some(session)) => Some(button.label("Go to session").on_click(go_to(session.clone()))),
        (None, None) => None,
    }
}

/// The button that goes on with a flow that waits for its approval.
pub fn review_button(flow: &Flow, id: &str) -> Button {
    let session = flow.id.clone();
    button("review", id, "Review").primary().on_click(move |_, window, cx| {
        let id = session.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_review(&id, window, cx));
    })
}

/// What the user can do with work that waits for its approval.
pub fn approval_buttons(flow: &Flow, id: &str, cx: &App) -> Vec<Button> {
    std::iter::once(review_button(flow, id)).chain(check_again_button(flow, id, cx)).collect()
}

/// The button that runs the checks that could not run, if there are any. A core
/// of another version may not know how.
pub fn check_again_button(flow: &Flow, id: &str, cx: &App) -> Option<Button> {
    let core = Core::global(cx);
    let core = core.read(cx);
    check_again_as(flow, id, core.stale(), core.is_decided(flow))
}

/// The same button, for a core that the caller has asked already: `stale` is
/// whether the core is of another version, `decided` whether the flow is.
pub fn check_again_as(flow: &Flow, id: &str, stale: bool, decided: bool) -> Option<Button> {
    let known = flow.can_check_again() && !stale;
    let button =
        || button("check-again", id, "Run checks again").tooltip("Runs the checks that could not run");
    known.then(|| decide_checks(button(), flow, ChecksDecision::Run, decided))
}

/// What the user can do with work whose checks wait for them: of a session that
/// stopped without finishing, or that changed something after it had finished.
pub fn checks_buttons(flow: &Flow, id: &str, cx: &App) -> Vec<Button> {
    let decided = Core::global(cx).read(cx).is_decided(flow);
    let run = button("run-checks", id, "Run checks").primary();
    let agent = button("agent-checks", id, "Let agent decide")
        .tooltip("The agent says whether what changed has to be checked");
    let asks = flow.stage == Stage::AskChecks;
    let skip = button("skip-checks", id, if asks { "Don't run" } else { "Skip checks" })
        .tooltip("Goes to your approval as it is");
    let mut buttons = vec![decide_checks(run, flow, ChecksDecision::Run, decided)];
    if asks {
        buttons.push(decide_checks(agent, flow, ChecksDecision::Agent, decided));
    }
    buttons.push(decide_checks(skip, flow, ChecksDecision::Skip, decided));
    buttons
}

fn decide_checks(button: Button, flow: &Flow, how: ChecksDecision, decided: bool) -> Button {
    let flow = flow.clone();
    button.disabled(decided).on_click(move |_, window, cx| {
        let (session, revision) = (flow.id.clone(), flow.revision);
        let request = Request::DecideChecks { origin: Origin::default(), flow: session, revision, how };
        Core::decide(&flow, request, window, cx, |e, window, cx| show_error(&e, window, cx));
    })
}

/// The agent of a check, if there is still something to see of it.
pub fn check_agent(check: &Check, cx: &App) -> Option<AgentId> {
    let id = check.agent.as_ref()?;
    Core::global(cx).read(cx).snapshot.agent(id).map(|agent| agent.id.clone())
}

/// The checks in the order in which they run, with the ones that run together
/// next to each other.
pub fn checks_row(flow: &Flow, id: &str, cx: &App) -> Option<Div> {
    if flow.checks.is_empty() {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let mut row = h_flex().flex_wrap().gap_1().text_xs();
    let mut group = None;
    for check in &flow.checks {
        if group.replace(check.group).is_some_and(|before| before != check.group) {
            row = row.child(Icon::new(IconName::ChevronRight).xsmall().text_color(muted));
        }
        let content = h_flex().gap_1().text_xs().child(check_icon(check, cx)).child(check.name.clone());
        let state = model::flow::check_state(check.state);
        let hint = match &check.summary {
            Some(summary) => format!("{state}: {}", model::plain(summary)),
            None => state.into(),
        };
        let name = SharedString::from(format!("check-{id}-{}", check.name));
        row = row.child(match check_agent(check, cx) {
            Some(agent) => Button::new(name)
                .ghost()
                .xsmall()
                .child(content)
                .accessibility_label(format!("{}, {state}", check.name))
                .tooltip(hint)
                .on_click(go_to_agent(agent))
                .into_any_element(),
            None => content
                .id(name)
                .px_1()
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .into_any_element(),
        });
    }
    Some(row)
}

/// A part of what is shown, under its name.
pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_2()
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(title.into()))
}

/// The risks that whoever did the work says are not real, all of it at sight:
/// nobody else said so.
pub fn dismissed_section(flow: &Flow, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let risks = flow.dismissed.iter().map(|risk| {
        let (title, reason) = (model::plain(&risk.title), risk.reason.clone());
        let place = model::flow::risk_place(&title).unwrap_or_default().to_owned();
        h_flex()
            .id(named("dismissed", &risk.id))
            .test_support()
            .aria_label(format!("Dismissed risk: {title}. {}", model::plain(&reason)))
            .items_start()
            .gap_2()
            .px_3()
            .py_2()
            .text_sm()
            .child(Icon::new(IconName::TriangleAlert).small().text_color(theme.warning).mt(rems(0.2)))
            .child(
                v_flex().flex_1().min_w_0().gap_1().child(names::stand_out(title, &[&place], cx)).child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(prose(named("dismissed-reason", &risk.id), reason)),
                ),
            )
    });
    let risks: Vec<_> = risks.collect();
    (!risks.is_empty()).then(|| section("Dismissed by the agent", cx).child(boxed(cx).children(risks)))
}

/// What belongs together.
pub fn boxed(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().rounded(theme.radius_lg).border_1().border_color(theme.border).overflow_hidden()
}

/// How a change of a file is told: its letter, its name and its color.
pub fn change_look(change: FileChange, cx: &App) -> (&'static str, &'static str, Hsla) {
    let theme = cx.theme();
    match change {
        FileChange::Added => ("A", "Added", theme.success),
        FileChange::Modified => ("M", "Modified", theme.info),
        FileChange::Deleted => ("D", "Deleted", theme.danger),
    }
}

/// How many lines came and went.
pub fn lines_changed(file: &ChangedFile, cx: &App) -> Option<Div> {
    let theme = cx.theme();
    let (added, removed) = file.lines.map(model::flow::lines)?;
    let row = h_flex().flex_shrink_0().gap_1().text_xs();
    let row = row.children(added.map(|n| div().text_color(theme.success).child(n)));
    Some(row.children(removed.map(|n| div().text_color(theme.danger).child(n))))
}
