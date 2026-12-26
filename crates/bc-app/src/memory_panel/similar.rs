//! A proposal next to what is saved about the same, in the memory of a project
//! and in the inbox.

use bc_proto::{Memory, MemoryDraft, Proposal, ProposalId};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Sizable, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::model::memory as model;
use crate::names;

/// The button that saves the proposals that are like nothing saved, and which
/// ones they are. The others are decided one by one. Nothing if all of them
/// are.
pub fn save_all(id: impl Into<ElementId>, proposals: &[Proposal]) -> Option<(Button, Vec<ProposalId>)> {
    let ids: Vec<_> = proposals.iter().filter(|p| p.similar.is_empty()).map(|p| p.id).collect();
    let label = match ids.len() {
        0 => return None,
        n if n == proposals.len() => "Save all".to_owned(),
        n => format!("Save the other {n}"),
    };
    Some((Button::new(id).small().outline().label(label), ids))
}

/// What a proposal, or a memory, says: `heading` tells which one it is. All
/// of it can be selected.
pub fn said(id: impl Into<ElementId>, heading: String, draft: &MemoryDraft, cx: &App) -> Stateful<Div> {
    let text = |id: &'static str, text: String| names::selectable(id, text, &[], cx);
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .gap_1()
        .p_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .text_sm()
        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(text("heading", heading)))
        .child(div().font_weight(FontWeight::MEDIUM).child(text("title", draft.title.clone())))
        .child(div().line_clamp(6).child(text("content", draft.content.clone())))
}

/// What to know before a proposal takes the place of a memory with another
/// topic: they may only share words, and then the saved one is lost.
pub fn other_topic(proposal: &MemoryDraft, saved: &MemoryDraft) -> Option<String> {
    let (new, old) = (proposal.topic.as_ref()?, saved.topic.as_ref()?);
    (new != old).then(|| {
        format!(
            "Their topics differ, {new} and {old}. Replace only if they are about the same: Save keeps both."
        )
    })
}

/// How a saved memory is called next to a proposal. `same` is whether it has
/// its topic.
pub fn saved_heading(memory: &Memory, same: bool) -> String {
    let kind = model::kind_name(memory.draft.kind);
    match same {
        true => format!("Saved, with the same topic · {kind}"),
        false => format!("Saved · {kind}"),
    }
}
