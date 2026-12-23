//! What several places show about a flow.

use bc_proto::{AgentId, Check, Flow, Origin, Request, SessionId};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::{Core, show_error};
use crate::model;
use crate::state_icon::check_icon;
use crate::workspace::Workspace;

/// A button of something that is repeated, named after it.
pub fn button(name: &str, id: &str, label: impl Into<SharedString>) -> Button {
    Button::new(SharedString::from(format!("{name}-{id}"))).small().label(label)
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

/// The button that goes on with a flow that waits for its approval.
pub fn review_button(flow: &Flow, id: &str) -> Button {
    let session = flow.session.clone();
    button("review", id, "Review").primary().on_click(move |_, window, cx| {
        let id = session.clone();
        Workspace::defer(window, cx, move |w, window, cx| w.open_review(&id, window, cx));
    })
}

/// What the user can do with a session that stopped without finishing.
pub fn stopped_buttons(flow: &Flow, id: &str, cx: &App) -> [Button; 2] {
    let decided = Core::global(cx).read(cx).is_decided(flow);
    let decide = |button: Button, run: bool| {
        let flow = flow.clone();
        button.disabled(decided).on_click(move |_, window, cx| {
            let (session, revision) = (flow.session.clone(), flow.revision);
            let request = Request::DecideChecks { origin: Origin::default(), session, revision, run };
            Core::decide(&flow, request, window, cx, |e, window, cx| show_error(&e, window, cx));
        })
    };
    let skip = button("skip-checks", id, "Skip checks").tooltip("Goes to your approval as it is");
    [decide(button("run-checks", id, "Run checks").primary(), true), decide(skip, false)]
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
