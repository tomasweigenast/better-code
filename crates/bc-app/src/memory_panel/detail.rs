//! The reading pane of a memory, its history, and the review of a proposal.

use bc_proto::{Memory, MemoryDraft, MemoryId, MemoryRevision, MemorySource, Proposal, ProposalId, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::form::Target;
use super::{MemoryPanel, Selection, similar};
use crate::model::memory as model;
use crate::names;
use crate::prose::prose;

impl MemoryPanel {
    /// Asks why a proposal is not needed, before it is rejected.
    pub(super) fn begin_reject(&mut self, id: ProposalId, window: &mut Window, cx: &mut Context<Self>) {
        let reason = cx.new(|cx| InputState::new(window, cx).placeholder("Why not? Optional"));
        self.rejecting = Some((id, reason));
        cx.notify();
    }

    /// The title, with what it is about and whether it is pinned.
    fn memory_head(&self, memory: &Memory, cx: &App) -> impl IntoElement + use<> {
        let folder = memory.draft.folder.and_then(|id| {
            let project = self.project(cx)?;
            Some(project.folders.iter().find(|folder| folder.id == id)?.alias.clone())
        });
        let about: Vec<_> = memory.draft.topic.iter().chain(&folder).cloned().collect();
        let about = names::stand_out(about.join(" · "), &[folder.as_deref().unwrap_or_default()], cx);
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(model::kind_name(memory.draft.kind))
                    .when(memory.pinned, |row| row.child(Icon::new(IconName::Pin).xsmall()))
                    .child(about),
            )
            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(memory.draft.title.clone()))
    }

    pub(super) fn render_memory(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(memory) = self.selected_memory() else { return div().into_any_element() };
        let id = memory.id;
        let deleting = self.deleting == Some(id);
        let pinned = memory.pinned;
        let pin = if pinned { "Unpin" } else { "Pin" };
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(Button::new("memory-edit").small().outline().label("Edit").on_click(
                cx.listener(move |this, _, window, cx| this.open_form(Target::Memory(id), window, cx)),
            ))
            .child(
                Button::new("memory-pin")
                    .small()
                    .ghost()
                    .label(pin)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_pinned(id, !pinned, cx))),
            )
            .child(
                Button::new("memory-history")
                    .small()
                    .ghost()
                    .label("History")
                    .on_click(cx.listener(move |this, _, _, cx| this.show_history(id, cx))),
            )
            .child(Button::new("memory-delete").small().ghost().label("Delete…").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.deleting = Some(id);
                    cx.notify();
                },
            )));
        let confirm = deleting.then(|| {
            v_flex()
                .gap_2()
                .p_3()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().danger)
                .child(div().text_sm().child(format!("Delete “{}”?", memory.draft.title)))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("Agents stop reading it. This cannot be undone."),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(Button::new("memory-delete-cancel").small().ghost().label("Cancel").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.deleting = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("memory-delete-confirm")
                                .small()
                                .danger()
                                .label("Delete")
                                .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
                        ),
                )
        });
        v_flex()
            .gap_4()
            .p_4()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(self.memory_head(memory, cx))
            .children(stale(memory, cx))
            .child(div().text_sm().child(prose(("memory-content", id as u64), memory.draft.content.clone())))
            .child(provenance(memory, cx))
            .child(actions)
            .children(confirm)
            .into_any_element()
    }

    pub(super) fn render_history(&self, id: MemoryId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.selected_memory().map(|m| m.draft.title.clone()).unwrap_or_default();
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = self
            .revisions
            .iter()
            .rev()
            .enumerate()
            .map(|(ix, revision)| {
                // Oldest first in the list, so the one before this one is next.
                let before = self.revisions.len().checked_sub(ix + 2).and_then(|i| self.revisions.get(i));
                revision_row(revision, before, cx)
            })
            .collect();
        let empty = self
            .revisions
            .is_empty()
            .then(|| div().text_sm().text_color(muted).child("Loading the history…"));
        v_flex()
            .gap_3()
            .p_4()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        v_flex().min_w_0().child(div().text_xs().text_color(muted).child("History")).child(
                            div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(title),
                        ),
                    )
                    .child(
                        Button::new("history-back").small().ghost().label("Back").on_click(
                            cx.listener(move |this, _, _, cx| this.select(Selection::Memory(id), cx)),
                        ),
                    ),
            )
            .children(empty)
            .children(rows)
    }

    pub(super) fn render_proposal(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(proposal) = self.selected_proposal() else { return div().into_any_element() };
        let id = proposal.id;
        let muted = cx.theme().muted_foreground;
        let reject = self.rejecting.clone().filter(|(rejected, _)| *rejected == id);
        let busy = self.busy;
        // Saving one with the topic of a memory is replacing that one.
        let changes_one = model::closest(proposal).is_some_and(|(_, same)| same);
        let save = (!changes_one).then(|| {
            Button::new("proposal-approve")
                .small()
                .primary()
                .label("Save")
                .loading(busy)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.approve(vec![id], None, cx)))
        });
        let alike = proposal.similar.iter().map(|memory| {
            let (old, same) = (memory.id, changes_one && proposal.draft.topic == memory.draft.topic);
            let replace = Button::new(SharedString::from(format!("proposal-replace-{old}")))
                .small()
                .outline()
                .label("Replace")
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.approve(vec![id], Some(old), cx)));
            similar::said(("saved", old as u64), similar::saved_heading(memory, same), &memory.draft, cx)
                .flex_none()
                .children(similar::other_topic(&proposal.draft, &memory.draft).map(|text| {
                    div()
                        .id(SharedString::from(format!("other-topic-{old}")))
                        .test_support()
                        .text_xs()
                        .text_color(cx.theme().warning)
                        .child(text)
                }))
                .child(h_flex().pt_1().child(replace))
        });
        let alike = (!proposal.similar.is_empty()).then(|| {
            v_flex()
                .gap_2()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Saved about the same"))
                .child(div().text_sm().text_color(muted).child(
                    "If this one says it better, it can take the place of another. What that one said stays in \
                     the history.",
                ))
                .children(alike)
        });
        let actions = h_flex()
            .gap_2()
            .flex_wrap()
            .children(save)
            .child(Button::new("proposal-edit").small().outline().label("Edit").disabled(busy).on_click(
                cx.listener(move |this, _, window, cx| this.open_form(Target::Proposal(id), window, cx)),
            ))
            .child(
                Button::new("proposal-reject")
                    .small()
                    .ghost()
                    .danger()
                    .label("Discard")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| this.begin_reject(id, window, cx))),
            );
        let rejecting = reject.map(|(_, reason)| {
            v_flex()
                .gap_2()
                .child(Input::new(&reason).id("proposal-reason").aria_label("Reason").small())
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("proposal-reject-cancel").small().ghost().label("Cancel").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.rejecting = None;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            Button::new("proposal-reject-confirm")
                                .small()
                                .danger()
                                .label("Discard proposal")
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let reason = this
                                        .rejecting
                                        .as_ref()
                                        .map(|(_, r)| r.read(cx).value().trim().to_owned());
                                    this.reject(vec![id], reason.unwrap_or_default(), cx);
                                })),
                        ),
                )
        });
        v_flex()
            .gap_4()
            .p_4()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Proposed · {}", model::kind_name(proposal.draft.kind))),
                    )
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(proposal.draft.title.clone()),
                    ),
            )
            .child(
                div().text_sm().child(prose(("proposal-content", id as u64), proposal.draft.content.clone())),
            )
            .child(proposal_provenance(proposal, cx))
            .child(actions)
            .children(rejecting)
            .children(alike)
            .into_any_element()
    }
}

/// Which of its files changed, and what to say about it.
fn stale(memory: &Memory, cx: &mut Context<MemoryPanel>) -> Option<impl IntoElement + use<>> {
    let id = memory.id;
    let files = &memory.trust.changed_files;
    if files.is_empty() {
        return None;
    }
    let names: Vec<_> = files.iter().map(String::as_str).collect();
    let text = format!("Changed or removed since this was saved: {}", names.join(", "));
    Some(
        h_flex()
            .items_start()
            .gap_3()
            .p_3()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().warning)
            .text_sm()
            .child(Icon::new(IconName::TriangleAlert).small().text_color(cx.theme().warning).mt(rems(0.2)))
            .child(
                v_flex().flex_1().min_w_0().gap_1().child(names::stand_out(text, &names, cx)).child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("Agents are told to check it. If it still holds, say so; if not, edit it."),
                ),
            )
            .child(
                Button::new("memory-confirm")
                    .small()
                    .outline()
                    .label("Still true")
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm(id, cx))),
            ),
    )
}

/// Who wrote it, from where, and when it last changed.
fn provenance(memory: &Memory, cx: &App) -> impl IntoElement + use<> {
    definitions(provenance_rows(memory), cx)
}

/// Who wrote it, where it came from and when it changed. A memory that the
/// user wrote does not repeat its source: "Written by you" says it.
fn provenance_rows(memory: &Memory) -> Vec<(&'static str, String)> {
    let mut rows = vec![("Written by", model::who(&memory.by))];
    if memory.by.source != MemorySource::User {
        rows.push(("Source", model::source_name(memory.by.source).to_owned()));
    }
    rows.extend(keywords_row(&memory.draft));
    rows.push(("Used", model::uses(memory, now())));
    rows.push((
        "Changed",
        format!("{} · revision {}", crate::model::when(now(), memory.updated_at), memory.revision),
    ));
    rows
}

fn proposal_provenance(proposal: &Proposal, cx: &App) -> impl IntoElement + use<> {
    let mut rows = vec![
        ("Proposed by", model::who(&proposal.by)),
        ("Source", model::source_name(proposal.by.source).to_owned()),
    ];
    rows.extend(keywords_row(&proposal.draft));
    rows.push(("Proposed", crate::model::when(now(), proposal.at)));
    definitions(rows, cx)
}

/// What else the search finds it with. Agents are not told.
fn keywords_row(draft: &MemoryDraft) -> Option<(&'static str, String)> {
    (!draft.keywords.is_empty()).then(|| ("Keywords", draft.keywords.clone()))
}

fn definitions<I>(rows: I, cx: &App) -> impl IntoElement + use<I>
where
    I: IntoIterator<Item = (&'static str, String)>,
{
    let muted = cx.theme().muted_foreground;
    v_flex().gap_1().text_sm().children(rows.into_iter().map(|(label, value)| {
        h_flex()
            .gap_3()
            .child(div().w_24().flex_shrink_0().text_color(muted).child(label))
            .child(div().min_w_0().child(value))
    }))
}

/// One version: its number, who wrote it, what changed from the one before,
/// and its first lines.
fn revision_row(
    revision: &MemoryRevision,
    before: Option<&MemoryRevision>,
    cx: &App,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let changed = match before {
        Some(before) => model::changed_fields(&before.draft, &revision.draft).join(", "),
        None => "created".into(),
    };
    let of = revision.replaced.map(|id| format!("m{id}, replaced · ")).unwrap_or_default();
    let head = format!(
        "{of}Revision {} · {} · {}",
        revision.revision,
        if revision.author.is_empty() { "you" } else { revision.author.as_str() },
        crate::model::when(now(), revision.at)
    );
    v_flex()
        .gap_1()
        .p_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .text_sm()
        .child(div().font_weight(FontWeight::MEDIUM).child(head))
        .child(div().text_xs().text_color(muted).child(format!("Changed: {changed}")))
        .child(div().text_xs().line_clamp(2).child(revision.draft.content.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bc_proto::{MemorySource, Provenance};

    fn memory_by(source: MemorySource) -> Memory {
        Memory {
            id: 1,
            project: 1,
            draft: MemoryDraft { title: "Postgres".into(), ..MemoryDraft::default() },
            pinned: false,
            by: Provenance { source, ..Provenance::default() },
            created_at: 0,
            updated_at: 0,
            revision: 1,
            trust: Default::default(),
        }
    }

    #[std::prelude::v1::test]
    fn a_memory_the_user_wrote_does_not_repeat_its_source() {
        let rows = provenance_rows(&memory_by(bc_proto::MemorySource::User));
        let labels: Vec<_> = rows.iter().map(|(label, _)| *label).collect();
        assert_eq!(labels, ["Written by", "Used", "Changed"], "{rows:?}");
    }

    #[std::prelude::v1::test]
    fn a_memory_found_in_the_work_says_where_it_came_from() {
        let rows = provenance_rows(&memory_by(bc_proto::MemorySource::Extraction));
        assert!(
            rows.iter().any(|(label, value)| *label == "Source" && value == "Found in finished work"),
            "{rows:?}"
        );
    }
}
