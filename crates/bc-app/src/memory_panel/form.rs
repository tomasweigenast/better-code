//! Writing a memory, or changing one: the draft stays here until it is saved,
//! even when the panel reloads around it.

use bc_proto::{
    FolderId, Memory, MemoryDraft, MemoryEdit, MemoryId, MemoryKind, Project, ProposalId, Reply, Request,
};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::model::memory as memory_model;

/// What the form changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    New,
    Memory(MemoryId),
    /// Changed before it is approved.
    Proposal(ProposalId),
}

/// What a form reports when the core has taken its draft.
pub enum FormEvent {
    /// The memory as the core has it now.
    Saved(Box<Reply>),
}

impl EventEmitter<FormEvent> for MemoryForm {}

pub struct MemoryForm {
    project: Project,
    target: Target,
    kind: MemoryKind,
    title: Entity<InputState>,
    content: Entity<TextareaState>,
    topic: Entity<InputState>,
    keywords: Entity<InputState>,
    /// `None` is the whole project.
    folder: Option<FolderId>,
    /// The revision of the memory when the form opened it.
    base: u32,
    /// The revision that the memory has now, if it is not `base`.
    changed_to: Option<u32>,
    /// The core's words for the draft, next to the form.
    error: Option<String>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

impl MemoryForm {
    pub fn new(
        project: Project,
        target: Target,
        draft: MemoryDraft,
        base: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("One line, e.g. “Use Postgres 16”"));
        let content = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("What is true here, and why it matters later")
                .auto_grow(3, 12)
        });
        let topic = cx.new(|cx| InputState::new(window, cx).placeholder("Optional, e.g. db/engine"));
        let keywords =
            cx.new(|cx| InputState::new(window, cx).placeholder("Optional, e.g. database, base de datos"));
        let subscriptions = vec![
            cx.observe(&title, |_, _, cx| cx.notify()),
            cx.observe(&content, |_, _, cx| cx.notify()),
            cx.observe(&topic, |_, _, cx| cx.notify()),
            cx.observe(&keywords, |_, _, cx| cx.notify()),
        ];
        let mut form = Self {
            project,
            target,
            kind: draft.kind,
            title,
            content,
            topic,
            keywords,
            folder: draft.folder,
            base,
            changed_to: None,
            error: None,
            saving: false,
            _subscriptions: subscriptions,
        };
        form.fill(&draft, window, cx);
        form
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// The memory this form changes, if it is one.
    pub fn memory_id(&self) -> Option<MemoryId> {
        match self.target {
            Target::Memory(id) => Some(id),
            _ => None,
        }
    }

    /// Sets the fields to a draft, dropping what was typed.
    fn fill(&mut self, draft: &MemoryDraft, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = draft.kind;
        self.folder = draft.folder;
        let (title, content, topic) = (draft.title.clone(), draft.content.clone(), draft.topic.clone());
        self.title.update(cx, |input, cx| input.set_value(title, window, cx));
        self.content.update(cx, |text, cx| text.set_value(content, window, cx));
        self.topic.update(cx, |input, cx| input.set_value(topic.unwrap_or_default(), window, cx));
        self.keywords.update(cx, |input, cx| input.set_value(draft.keywords.clone(), window, cx));
    }

    pub fn draft(&self, cx: &App) -> MemoryDraft {
        let topic = self.topic.read(cx).value().trim().to_owned();
        MemoryDraft {
            kind: self.kind,
            title: self.title.read(cx).value().trim().to_owned(),
            content: self.content.read(cx).value().trim().to_owned(),
            topic: (!topic.is_empty()).then_some(topic),
            folder: self.folder,
            keywords: self.keywords.read(cx).value().trim().to_owned(),
        }
    }

    /// The memory changed under the form: the draft stays until the user
    /// chooses between reloading and saving over it.
    pub fn note_changed(&mut self, revision: u32, cx: &mut Context<Self>) {
        if revision != self.base {
            self.changed_to = Some(revision);
            cx.notify();
        }
    }

    /// Takes the fresh version of the memory, and drops the draft.
    pub fn reload(&mut self, memory: &Memory, window: &mut Window, cx: &mut Context<Self>) {
        self.base = memory.revision;
        self.changed_to = None;
        self.error = None;
        self.fill(&memory.draft, window, cx);
        cx.notify();
    }

    /// Saves over a change that came meanwhile.
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(revision) = self.changed_to.take() {
            self.base = revision;
            cx.notify();
        }
    }

    fn request(&self, cx: &App) -> Request {
        let draft = self.draft(cx);
        let origin = memory_model::origin(&self.project);
        let action = match self.target {
            Target::New => bc_proto::MemoryAction::Add { draft, pinned: false },
            Target::Memory(memory) => bc_proto::MemoryAction::Edit { memory, edit: self.edit(&draft) },
            Target::Proposal(proposal) => {
                bc_proto::MemoryAction::EditProposal { proposal, edit: self.edit(&draft) }
            }
        };
        Request::Memory { origin, action }
    }

    /// Every field, because the form shows all of them: an empty topic or no
    /// keywords removes them, and folder 0 is the whole project.
    fn edit(&self, draft: &MemoryDraft) -> MemoryEdit {
        MemoryEdit {
            kind: Some(draft.kind),
            title: Some(draft.title.clone()),
            content: Some(draft.content.clone()),
            topic: Some(draft.topic.clone().unwrap_or_default()),
            folder: Some(draft.folder.unwrap_or(0)),
            keywords: Some(draft.keywords.clone()),
        }
    }

    /// Sends the draft. A form that is sending does not send again.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || !memory_model::is_complete(&self.draft(cx)) {
            return;
        }
        self.keep_draft(cx);
        self.saving = true;
        self.error = None;
        cx.notify();
        let reply = Core::request(self.request(cx), cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when the form was closed: nobody is waiting for it.
            let _ = this.update_in(cx, |this, _, cx| {
                this.saving = false;
                match reply {
                    Ok(reply) => cx.emit(FormEvent::Saved(Box::new(reply))),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn kind_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kinds = memory_model::KINDS.map(|kind| {
            let id = SharedString::from(format!("kind-{kind:?}"));
            Button::new(id)
                .small()
                .label(memory_model::kind_name(kind))
                .selected(self.kind == kind)
                .disabled(self.saving)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = kind;
                    cx.notify();
                }))
        });
        ButtonGroup::new("form-kind").outline().small().children(kinds)
    }

    fn folder_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = match self.folder.and_then(|id| self.project.folders.iter().find(|f| f.id == id)) {
            Some(folder) => format!("Folder: {}", folder.alias),
            None => "Folder: all of the project".into(),
        };
        let form = cx.entity().downgrade();
        let folders = self.project.folders.clone();
        Button::new("form-folder").small().outline().label(label).disabled(self.saving).dropdown_menu(
            move |menu, _, _| {
                let form = form.clone();
                let set = move |folder: Option<FolderId>| {
                    let form = form.clone();
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = form.update(cx, |this, cx| {
                            this.folder = folder;
                            cx.notify();
                        });
                    }
                };
                let menu =
                    menu.item(component::menu::PopupMenuItem::new("All of the project").on_click(set(None)));
                folders.iter().fold(menu, |menu, folder| {
                    menu.item(
                        component::menu::PopupMenuItem::new(folder.alias.clone())
                            .on_click(set(Some(folder.id))),
                    )
                })
            },
        )
    }
}

impl Render for MemoryForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let complete = memory_model::is_complete(&self.draft(cx));
        let proposal = matches!(self.target, Target::Proposal(_));
        let label = match self.target {
            Target::New => "Save",
            Target::Memory(_) => "Save changes",
            Target::Proposal(_) => "Approve with changes",
        };
        let changed = self.changed_to.map(|revision| {
            v_flex()
                .gap_2()
                .p_3()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().warning)
                .text_sm()
                .child(format!(
                    "This memory changed while you were editing (revision {}). Your draft is kept.",
                    revision
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("form-reload")
                                .small()
                                .outline()
                                .label("Reload the new version")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.request_reload(window, cx);
                                })),
                        )
                        .child(
                            Button::new("form-keep")
                                .small()
                                .ghost()
                                .label("Save my version")
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        ),
                )
        });
        let error =
            self.error.clone().map(|error| div().text_sm().text_color(cx.theme().danger).child(error));
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Kind"))
                    .child(self.kind_buttons(cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Title"))
                    .child(
                        Input::new(&self.title).id("memory-title").aria_label("Title").disabled(self.saving),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Content"))
                    .child(
                        div()
                            .id("memory-content")
                            .test_support()
                            .child(Textarea::new(&self.content).aria_label("Content").disabled(self.saving)),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("Topic"))
                            .child(
                                Input::new(&self.topic)
                                    .id("memory-topic")
                                    .aria_label("Topic")
                                    .small()
                                    .disabled(self.saving),
                            ),
                    )
                    .child(self.folder_button(cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Keywords · only for the search"),
                    )
                    .child(
                        Input::new(&self.keywords)
                            .id("memory-keywords")
                            .aria_label("Keywords")
                            .small()
                            .disabled(self.saving),
                    ),
            )
            .children(changed)
            .children(error)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("form-save")
                            .small()
                            .primary()
                            .label(label)
                            .loading(self.saving)
                            .disabled(!complete || self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .when(proposal, |row| {
                        row.child(
                            Button::new("form-proposal-note")
                                .small()
                                .ghost()
                                .disabled(true)
                                .label("Changes to a proposal are kept until you approve it"),
                        )
                    }),
            )
    }
}

impl MemoryForm {
    /// Fetches the memory again, so that the draft can be replaced by it.
    fn request_reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changed_to = None;
        cx.notify();
        let Some(id) = self.memory_id() else { return };
        let origin = memory_model::origin(&self.project);
        let request = Request::Memory { origin, action: bc_proto::MemoryAction::Get { memory: id } };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Reply::Memory(memory)) = reply.await {
                let _ = this.update_in(cx, |this, window, cx| this.reload(&memory, window, cx));
            }
        })
        .detach();
    }
}
