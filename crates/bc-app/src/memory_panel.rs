//! What a project remembers: its memories, the proposals that wait for the
//! user, and the scan of its files, in a tab.

mod detail;
mod form;
pub mod similar;

use std::time::Duration;

use bc_proto::{
    AgentId, Found, Memory, MemoryAction, MemoryId, MemoryKind, MemoryRevision, ProjectId, Proposal,
    ProposalId, Reply, Request, now,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::Core;
use crate::model::memory::{self as model, Doubt};
use crate::names;
use crate::workspace::Workspace;
use form::{FormEvent, MemoryForm, Target};

pub const PANEL_NAME: &str = "memory";

/// How long the words are left alone before a search of them.
const SEARCH_DELAY: Duration = Duration::from_millis(300);
/// How many memories a search looks at, to show the doubtful ones of them.
const DOUBTFUL: usize = 50;

/// What the right side shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Selection {
    None,
    Memory(MemoryId),
    /// Its history, in place of the memory.
    History(MemoryId),
    Proposal(ProposalId),
}

/// How the list was last filled.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Loaded {
    Waiting,
    Ready,
    Failed(String),
}

pub struct MemoryPanel {
    project: ProjectId,
    core: Entity<Core>,
    focus: FocusHandle,
    query: Entity<InputState>,
    /// The words that the list is the answer to.
    searched: String,
    kind: Option<MemoryKind>,
    /// Only the ones that somebody should look at again.
    doubt: Option<Doubt>,
    memories: Vec<Memory>,
    /// How the last search chose them, and what went wrong with a model.
    found: Option<Found>,
    /// A search with a model is running; it can take seconds.
    searching: bool,
    /// The last request that replaces the list: older answers are dropped.
    seq: u64,
    /// Counts the keys typed, so that a search waits for a pause.
    typing: u64,
    search_timer: Option<Task<()>>,
    proposals: Vec<Proposal>,
    loaded: Loaded,
    /// The revision of the project memory that the lists were loaded at.
    revision: Option<u64>,
    selection: Selection,
    /// The versions of the selected memory, oldest first.
    revisions: Vec<MemoryRevision>,
    form: Option<Entity<MemoryForm>>,
    /// The memory whose removal waits for the confirmation.
    deleting: Option<MemoryId>,
    /// The proposal that is being rejected, and why.
    rejecting: Option<(ProposalId, Entity<InputState>)>,
    /// The scan of the files, and the focus that it is given.
    scan_open: bool,
    scan_focus: Entity<InputState>,
    scan: Option<AgentId>,
    /// Why the last scan ended without what it was asked for.
    scan_problem: Option<String>,
    /// Until the core has the request of the scan.
    scanning: bool,
    /// Until the core has the answer of an action on a memory.
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl MemoryPanel {
    pub fn new(project: ProjectId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search memory"));
        let scan_focus = cx.new(|cx| InputState::new(window, cx).placeholder("Optional: what to look for"));
        let subscriptions = vec![
            cx.observe(&core, |this, core, cx| {
                let memory = core.read(cx).snapshot.memory(this.project).map(|m| m.revision);
                let memory = memory.unwrap_or(0);
                if this.revision != Some(memory) && core.read(cx).is_loaded() {
                    this.revision = Some(memory);
                    this.reload(cx);
                }
                this.scan_finished(cx);
                cx.notify();
            }),
            cx.subscribe_in(&query, window, |this, _, event, _, cx| match event {
                InputEvent::Change => this.search_later(cx),
                InputEvent::PressEnter { .. } => this.search(true, cx),
                _ => {}
            }),
            cx.observe(&scan_focus, |_, _, cx| cx.notify()),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let mut this = Self {
            project,
            core,
            focus,
            query,
            searched: String::new(),
            kind: None,
            doubt: None,
            memories: vec![],
            found: None,
            searching: false,
            seq: 0,
            typing: 0,
            search_timer: None,
            proposals: vec![],
            loaded: Loaded::Waiting,
            revision: None,
            selection: Selection::None,
            revisions: vec![],
            form: None,
            deleting: None,
            rejecting: None,
            scan_open: false,
            scan_focus,
            scan: None,
            scan_problem: None,
            scanning: false,
            busy: false,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn project_id(&self) -> ProjectId {
        self.project
    }

    /// The project, if the core still has it.
    fn project(&self, cx: &App) -> Option<bc_proto::Project> {
        self.core.read(cx).snapshot.project(self.project).cloned()
    }

    /// Whether memory is on for this project's core.
    fn enabled(&self, cx: &App) -> bool {
        self.core.read(cx).snapshot.settings.memory.enabled
    }

    /// Sends a request about the memory of the project. The answer goes to
    /// `done` unless the panel is gone.
    fn ask(
        &mut self,
        action: MemoryAction,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, anyhow::Result<Reply>, &mut Context<Self>) + 'static,
    ) {
        let Some(project) = self.project(cx) else { return };
        let request = Request::Memory { origin: model::origin(&project), action };
        let reply = Core::request(request, cx);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            // Fails when the panel was closed: nobody is waiting for it.
            let _ = this.update(cx, |this, cx| done(this, reply, cx));
        })
        .detach();
    }

    /// Fills the lists again: what the words find, or the last ones, and the
    /// proposals that wait.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.enabled(cx) {
            return cx.notify();
        }
        let query = self.searched.clone();
        let kind = self.kind;
        let action = match query.trim().is_empty() {
            true => MemoryAction::List { kind },
            false => MemoryAction::Search { query, kind, limit: self.limit(), text_only: true },
        };
        self.seq += 1;
        let seq = self.seq;
        self.ask(action, cx, move |this, reply, cx| {
            // The newest request has the answer that counts.
            if seq != this.seq {
                return;
            }
            match reply {
                Ok(Reply::Memories(memories)) => this.show_list(memories, None, cx),
                Ok(Reply::Found(found)) => {
                    let memories = found.memories.clone();
                    this.show_list(memories, Some(found), cx);
                }
                Ok(_) => {}
                Err(e) => {
                    this.loaded = Loaded::Failed(format!("{e:#}"));
                    cx.notify();
                }
            }
        });
        self.ask(MemoryAction::Pending, cx, |this, reply, cx| {
            if let Ok(Reply::Proposals(proposals)) = reply {
                this.proposals = proposals;
                this.proposals.sort_by_key(|p| p.at);
                cx.notify();
            }
        });
    }

    fn show_list(&mut self, mut memories: Vec<Memory>, found: Option<Found>, cx: &mut Context<Self>) {
        model::sort(&mut memories);
        self.memories = memories;
        self.found = found;
        self.searching = false;
        self.loaded = Loaded::Ready;
        self.check_form(cx);
        // A selected memory that is gone closes its reading pane.
        if let Selection::Memory(id) | Selection::History(id) = self.selection
            && !self.memories.iter().any(|m| m.id == id)
        {
            self.selection = Selection::None;
        }
        cx.notify();
    }

    /// Whether the memory of the open form changed under it.
    fn check_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form.clone() else { return };
        let Some(id) = form.read(cx).memory_id() else { return };
        if let Some(memory) = self.memories.iter().find(|m| m.id == id).map(|m| m.revision) {
            form.update(cx, |form, cx| form.note_changed(memory, cx));
        }
    }

    /// Searches after a pause in the typing; the words alone, without a
    /// model.
    fn search_later(&mut self, cx: &mut Context<Self>) {
        self.typing += 1;
        let typing = self.typing;
        self.search_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.typing == typing {
                    this.search(false, cx);
                }
            });
        }));
        cx.notify();
    }

    /// Asks for the memories of the words: with a model if `model` is set.
    fn search(&mut self, model: bool, cx: &mut Context<Self>) {
        self.search_timer = None;
        self.seq += 1;
        let seq = self.seq;
        let query = self.query.read(cx).value().trim().to_owned();
        self.searched = query.clone();
        if query.is_empty() {
            self.found = None;
            self.searching = false;
            return self.reload(cx);
        }
        self.searching = model;
        let action = MemoryAction::Search { query, kind: self.kind, limit: self.limit(), text_only: !model };
        self.ask(action, cx, move |this, reply, cx| {
            if this.seq != seq {
                return;
            }
            match reply {
                Ok(Reply::Found(found)) => {
                    let memories = found.memories.clone();
                    this.show_list(memories, Some(found), cx);
                }
                Ok(_) => {}
                Err(e) => {
                    this.searching = false;
                    this.found = Some(Found { note: Some(format!("{e:#}")), ..Found::default() });
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    fn set_kind(&mut self, kind: Option<MemoryKind>, cx: &mut Context<Self>) {
        self.kind = kind;
        self.search(false, cx);
    }

    /// Shows only the ones with this doubt, or all again.
    fn toggle_doubt(&mut self, doubt: Doubt, cx: &mut Context<Self>) {
        self.doubt = (self.doubt != Some(doubt)).then_some(doubt);
        self.search(false, cx);
    }

    /// How many a search brings, if it is not the usual.
    fn limit(&self) -> Option<usize> {
        self.doubt.map(|_| DOUBTFUL)
    }

    /// Shows another memory. An open form keeps its draft and stays on top.
    fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.deleting = None;
        self.rejecting = None;
        self.selection = selection;
        cx.notify();
    }

    fn selected_memory(&self) -> Option<&Memory> {
        match self.selection {
            Selection::Memory(id) | Selection::History(id) => self.memories.iter().find(|m| m.id == id),
            _ => None,
        }
    }

    fn selected_proposal(&self) -> Option<&Proposal> {
        match self.selection {
            Selection::Proposal(id) => self.proposals.iter().find(|p| p.id == id),
            _ => None,
        }
    }

    /// Opens the history of a memory, and fetches its versions.
    fn show_history(&mut self, id: MemoryId, cx: &mut Context<Self>) {
        self.select(Selection::History(id), cx);
        self.ask(MemoryAction::History { memory: id }, cx, move |this, reply, cx| {
            if let Ok(Reply::Revisions(revisions)) = reply {
                if this.selection == Selection::History(id) {
                    this.revisions = revisions;
                }
                cx.notify();
            }
        });
    }

    /// Writes a new memory, or changes one: the form stays until the core
    /// has taken it.
    fn open_form(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else { return };
        let (draft, base) = match target {
            Target::New => (Default::default(), 0),
            Target::Memory(id) => match self.memories.iter().find(|m| m.id == id) {
                Some(memory) => (memory.draft.clone(), memory.revision),
                None => return,
            },
            Target::Proposal(id) => match self.proposals.iter().find(|p| p.id == id) {
                Some(proposal) => (proposal.draft.clone(), 0),
                None => return,
            },
        };
        let form = cx.new(|cx| MemoryForm::new(project, target, draft, base, window, cx));
        let subscription = cx.subscribe_in(&form, window, |this, _, event, _, cx| match event {
            FormEvent::Saved(reply) => this.saved(reply, cx),
        });
        self._subscriptions.push(subscription);
        self.form = Some(form);
        self.deleting = None;
        cx.notify();
    }

    /// The core has taken a form: the memory is shown as it has it now.
    fn saved(&mut self, reply: &Reply, cx: &mut Context<Self>) {
        match reply {
            Reply::Memory(memory) => {
                let id = memory.id;
                self.form = None;
                self.reload(cx);
                self.select(Selection::Memory(id), cx);
            }
            Reply::Proposals(proposals) => {
                // Changed, not approved: the proposal stays for review.
                let id = proposals.first().map(|p| p.id);
                self.form = None;
                self.proposals = proposals.clone();
                if let Some(id) = id {
                    self.select(Selection::Proposal(id), cx);
                }
            }
            _ => self.form = None,
        }
        cx.notify();
    }

    fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    fn set_pinned(&mut self, id: MemoryId, pinned: bool, cx: &mut Context<Self>) {
        self.ask(MemoryAction::Pin { memory: id, pinned }, cx, |this, reply, cx| {
            if let Ok(Reply::Memory(memory)) = reply {
                this.replace(*memory);
                cx.notify();
            }
        });
    }

    /// The user looked at it, and its files say the same as it does.
    fn confirm(&mut self, id: MemoryId, cx: &mut Context<Self>) {
        self.ask(MemoryAction::Confirm { memory: id }, cx, |this, reply, cx| match reply {
            Ok(Reply::Memory(memory)) => {
                this.replace(*memory);
                cx.notify();
            }
            Ok(_) => {}
            Err(e) => this.report(&e, cx),
        });
    }

    /// Puts the memory the core sent in place of the one that was shown.
    fn replace(&mut self, memory: Memory) {
        match self.memories.iter_mut().find(|m| m.id == memory.id) {
            Some(old) => *old = memory,
            None => self.memories.push(memory),
        }
        model::sort(&mut self.memories);
    }

    fn remove(&mut self, id: MemoryId, cx: &mut Context<Self>) {
        self.deleting = None;
        self.ask(MemoryAction::Remove { memory: id }, cx, move |this, reply, cx| match reply {
            Ok(_) => {
                this.memories.retain(|m| m.id != id);
                if matches!(this.selection, Selection::Memory(s) | Selection::History(s) if s == id) {
                    this.selection = Selection::None;
                }
                this.reload(cx);
                cx.notify();
            }
            Err(e) => this.report(&e, cx),
        });
        cx.notify();
    }

    /// Saves the proposals. One can take the place of a memory.
    fn approve(&mut self, ids: Vec<ProposalId>, replace: Option<MemoryId>, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        self.ask(MemoryAction::Approve { proposals: ids, replace }, cx, move |this, reply, cx| {
            this.busy = false;
            match reply {
                Ok(_) => {
                    this.selection = Selection::None;
                    this.reload(cx);
                }
                Err(e) => this.report(&e, cx),
            }
            cx.notify();
        });
    }

    fn reject(&mut self, ids: Vec<ProposalId>, reason: String, cx: &mut Context<Self>) {
        self.busy = true;
        self.rejecting = None;
        cx.notify();
        self.ask(MemoryAction::Reject { proposals: ids, reason }, cx, |this, reply, cx| {
            this.busy = false;
            match reply {
                Ok(_) => {
                    this.selection = Selection::None;
                    this.reload(cx);
                }
                Err(e) => this.report(&e, cx),
            }
            cx.notify();
        });
    }

    /// Shows what the core refused where the user can read it: next to the
    /// panel, not in a log.
    fn report(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        self.found = Some(Found { note: Some(format!("{error:#}")), ..Found::default() });
        cx.notify();
    }

    /// Turns memory on for the project's core, from the button of the off
    /// state.
    fn turn_on(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else { return };
        let changes = json!({ "memory": { "enabled": true } });
        let origin = model::origin(&project);
        let request = Request::ChangeSettings { origin, changes };
        let reply = Core::request(request, cx);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let _ = this.update(cx, |this, cx| {
                match reply {
                    Ok(_) => this.reload(cx),
                    Err(e) => this.report(&e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts an agent that looks for memories in the files of the project.
    fn start_scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning || self.scan.is_some() {
            return;
        }
        let focus = self.scan_focus.read(cx).value().trim().to_owned();
        self.scanning = true;
        self.scan_problem = None;
        cx.notify();
        self.ask(MemoryAction::Scan { focus, choice: Default::default() }, cx, |this, reply, cx| {
            this.scanning = false;
            match reply {
                Ok(Reply::Agent(agent)) => this.scan = Some(agent.id),
                Ok(_) => {}
                Err(e) => this.report(&e, cx),
            }
            cx.notify();
        });
    }

    /// The scan is over when its agent is no longer working.
    /// Forgets the scan once its agent is over, and keeps why it ended when
    /// it did not finish its work.
    fn scan_finished(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.scan.clone() else { return };
        let snapshot = &self.core.read(cx).snapshot;
        let agent = snapshot.agent(&id);
        if agent.is_some_and(|agent| agent.active() || agent.needs_user()) {
            return;
        }
        self.scan_problem = agent
            .and_then(crate::model::agent_problem)
            .map(|problem| format!("The scan did not finish. {problem}"));
        self.scan = None;
        cx.notify();
    }

    fn stop_scan(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = self.scan.clone() else { return };
        Core::request(Request::StopAgent { agent }, cx).detach();
    }

    /// The tab of the agent that scans, in its transcript.
    fn open_scan(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = self.scan.clone() else { return };
        Workspace::defer(window, cx, move |workspace, window, cx| workspace.open_agent(&agent, window, cx));
    }

    /// A proposal that is kept without being changed or approved.
    fn proposals_count(&self) -> usize {
        self.proposals.len()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let kinds = [
            None,
            Some(MemoryKind::Decision),
            Some(MemoryKind::Convention),
            Some(MemoryKind::Gotcha),
            Some(MemoryKind::Fact),
        ];
        let filters = kinds.map(|kind| {
            let (id, label) = match kind {
                None => ("kind-all".to_owned(), "All".to_owned()),
                Some(kind) => (format!("kind-{kind:?}"), model::kind_name(kind).to_owned()),
            };
            Button::new(SharedString::from(id))
                .small()
                .label(label)
                .selected(self.kind == kind)
                .on_click(cx.listener(move |this, _, _, cx| this.set_kind(kind, cx)))
        });
        let doubts = Doubt::ALL.map(|doubt| {
            Button::new(SharedString::from(format!("doubt-{doubt:?}")))
                .small()
                .ghost()
                .label(doubt.name())
                .tooltip(doubt.about())
                .selected(self.doubt == Some(doubt))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_doubt(doubt, cx)))
        });
        let scan = Button::new("memory-scan")
            .small()
            .ghost()
            .icon(IconName::ScanSearch)
            .label("Scan files…")
            .selected(self.scan_open)
            .disabled(!self.enabled(cx) || self.scanning || self.scan.is_some())
            .on_click(cx.listener(|this, _, _, cx| {
                this.scan_open = !this.scan_open;
                cx.notify();
            }));
        let new = Button::new("memory-new")
            .small()
            .primary()
            .icon(IconName::Plus)
            .label("New memory")
            .disabled(!self.enabled(cx))
            .on_click(cx.listener(|this, _, window, cx| this.open_form(Target::New, window, cx)));
        v_flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(
                        Input::new(&self.query).id("memory-query").aria_label("Search memory").small(),
                    ))
                    .child(new),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(ButtonGroup::new("memory-kinds").ghost().small().children(filters))
                    .child(div().w_px().h_4().bg(cx.theme().border))
                    .children(doubts)
                    .child(div().flex_1())
                    .child(scan),
            )
    }

    /// What the search says about itself, in a muted line. Nothing when there
    /// is nothing to say.
    fn render_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let muted = cx.theme().muted_foreground;
        let search = self.search_text();
        let learning = self.learning(cx);
        let text = match (search, learning) {
            (None, 0) => return None,
            (None, n) => format!("Learning from finished work: {n} running."),
            (Some(search), 0) => search,
            (Some(search), n) => format!("{search} Learning from finished work: {n} running."),
        };
        Some(div().px_3().py_1().text_xs().text_color(muted).child(text))
    }

    /// What the search says, while it runs or once its answer is there.
    fn search_text(&self) -> Option<String> {
        if self.searching {
            return Some("Searching with a model. This can take a few seconds.".to_owned());
        }
        let found = self.found.as_ref()?;
        let how = match found.method {
            bc_proto::SearchMethod::Text if found.memories.is_empty() => "Nothing matches the words.".into(),
            bc_proto::SearchMethod::Text => format!("{} found by the words.", found.memories.len()),
            bc_proto::SearchMethod::Model => format!("{} chosen by a model.", found.memories.len()),
            bc_proto::SearchMethod::Recent => "The last ones.".into(),
        };
        Some(match &found.note {
            Some(note) => format!("{how} The model could not help: {note}"),
            None => how,
        })
    }

    /// How many agents of this project learn from the work right now.
    fn learning(&self, cx: &App) -> usize {
        crate::model::learning(&self.core.read(cx).snapshot, self.project)
    }

    fn render_scan(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let agent = self.scan.as_ref().and_then(|id| self.core.read(cx).snapshot.agent(id).cloned());
        if let Some(agent) = agent {
            let muted = cx.theme().muted_foreground;
            let state = crate::model::agent_state(&agent);
            return Some(
                h_flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .child(Icon::new(IconName::ScanSearch).small().text_color(muted))
                    .child(div().flex_1().min_w_0().truncate().child(format!("Scanning the files · {state}")))
                    .child(
                        Button::new("scan-open")
                            .small()
                            .ghost()
                            .label("Transcript")
                            .on_click(cx.listener(|this, _, window, cx| this.open_scan(window, cx))),
                    )
                    .child(
                        Button::new("scan-stop")
                            .small()
                            .outline()
                            .label("Stop")
                            .on_click(cx.listener(|this, _, _, cx| this.stop_scan(cx))),
                    )
                    .into_any_element(),
            );
        }
        let problem = self.scan_problem.clone().map(|problem| {
            div()
                .id("scan-problem")
                .test_support()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_sm()
                .text_color(cx.theme().danger)
                .child(problem)
                .into_any_element()
        });
        if !self.scan_open {
            return problem;
        }
        let project = self.project(cx).map(|p| p.name).unwrap_or_default();
        let start = Button::new("scan-start")
            .small()
            .primary()
            .label("Start scan")
            .loading(self.scanning)
            .disabled(self.scanning)
            .on_click(cx.listener(|this, _, _, cx| this.start_scan(cx)));
        Some(
            v_flex()
                .children(problem)
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .text_sm()
                .child(names::stand_out(
                    format!("An agent reads the files of {project} and proposes what to remember."),
                    &[&project],
                    cx,
                ))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.scan_focus).id("scan-focus").aria_label("Focus").small(),
                            ),
                        )
                        .child(start),
                )
                .into_any_element(),
        )
    }

    /// The proposals, as one group above the list.
    fn render_proposals(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.proposals.is_empty() {
            return None;
        }
        let count = self.proposals_count();
        // The tab says of which project.
        let heading = format!("{} to review", pluralize(count, "memory", "memories"));
        let approve = similar::save_all("approve-all", &self.proposals).map(|(button, ids)| {
            button
                .loading(self.busy)
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, _, cx| this.approve(ids.clone(), None, cx)))
        });
        let rows = self.proposals.iter().map(|proposal| {
            let id = proposal.id;
            let selected = self.selection == Selection::Proposal(id);
            let title = proposal.draft.title.clone();
            let by = model::who(&proposal.by);
            let kind = model::kind_name(proposal.draft.kind);
            let like = if proposal.similar.is_empty() { "" } else { " · like one saved" };
            div()
                .id(SharedString::from(format!("proposal-row-{id}")))
                .test_support()
                .px_2()
                .py_1()
                .rounded(cx.theme().radius)
                .when(selected, |row| row.bg(cx.theme().list_active))
                .hover(|row| row.bg(cx.theme().list_hover))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.select(Selection::Proposal(id), cx)))
                .child(div().text_sm().truncate().child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(format!("{kind} · {by}{like}")),
                )
        });
        Some(
            v_flex()
                .gap_1()
                .px_2()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .px_2()
                        .justify_between()
                        .gap_2()
                        .child(div().text_sm().min_w_0().flex_1().child(heading))
                        .children(approve),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let shown = self.memories.iter().filter(|memory| self.doubt.is_none_or(|doubt| doubt.is_of(memory)));
        let rows: Vec<_> = shown.map(|memory| self.render_row(memory, cx)).collect();
        let empty = if !rows.is_empty() {
            None
        } else if let Loaded::Failed(error) = &self.loaded {
            Some(
                div()
                    .px_3()
                    .py_4()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(format!("Couldn’t load the memory: {error}")),
            )
        } else if let Some(doubt) = self.doubt {
            let text = match doubt {
                Doubt::FilesChanged => "No memory here names a file that changed.",
                Doubt::NeverUsed => "No memory here has gone 30 days without being used.",
            };
            Some(div().px_3().py_4().text_sm().text_color(muted).child(text))
        } else if !self.searched.trim().is_empty() {
            Some(
                div()
                    .px_3()
                    .py_4()
                    .text_sm()
                    .text_color(muted)
                    .child("Nothing matches. Try other words, or a model search with Enter."),
            )
        } else if self.kind.is_some() {
            Some(div().px_3().py_4().text_sm().text_color(muted).child("No memories of this kind."))
        } else {
            Some(
                div()
                    .px_3()
                    .py_4()
                    .text_sm()
                    .text_color(muted)
                    .child("Nothing is remembered yet. Write one, or let an agent propose them."),
            )
        };
        v_flex()
            .id("memory-list")
            .w_80()
            .flex_shrink_0()
            .min_h_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .overflow_y_scrollbar()
            .child(
                self.render_proposals(cx)
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
            )
            .child(v_flex().p_1().gap_px().children(rows))
            .children(empty)
    }

    fn render_row(&self, memory: &Memory, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = memory.id;
        let selected = matches!(self.selection, Selection::Memory(s) | Selection::History(s) if s == id);
        let muted = cx.theme().muted_foreground;
        let is_stale = Doubt::FilesChanged.is_of(memory);
        let meta = format!(
            "{} · {} · {}",
            model::kind_name(memory.draft.kind),
            model::who(&memory.by),
            crate::model::ago(now(), model::changed_at(memory))
        );
        h_flex()
            .id(SharedString::from(format!("memory-row-{id}")))
            .test_support()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(cx.theme().radius)
            .when(selected, |row| row.bg(cx.theme().list_active))
            .hover(|row| row.bg(cx.theme().list_hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.select(Selection::Memory(id), cx)))
            .child(
                div()
                    .w_4()
                    .flex_shrink_0()
                    .when(memory.pinned, |pin| pin.child(Icon::new(IconName::Pin).small().text_color(muted))),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_sm().truncate().child(memory.draft.title.clone()))
                    .child(div().text_xs().text_color(muted).truncate().child(meta))
                    .when(is_stale, |column| {
                        let icon = Icon::new(IconName::TriangleAlert).xsmall().text_color(cx.theme().warning);
                        column.child(
                            h_flex()
                                .id(SharedString::from(format!("memory-stale-{id}")))
                                .test_support()
                                .gap_1()
                                .text_xs()
                                .child(icon)
                                .child(Doubt::FilesChanged.name()),
                        )
                    }),
            )
    }

    /// What the panel shows when memory is off.
    fn render_off(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(Icon::new(IconName::BookOpen).large().text_color(muted))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Memory is off"))
            .child(div().max_w_96().text_sm().text_color(muted).text_center().child(
                "Memory keeps what agents should know about this project: decisions, conventions and \
                     gotchas. Agents read it when they start. Nothing is sent anywhere until you turn it on.",
            ))
            .child(
                Button::new("memory-turn-on")
                    .small()
                    .primary()
                    .label("Turn on memory")
                    .on_click(cx.listener(|this, _, _, cx| this.turn_on(cx))),
            )
    }

    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        match &self.selection {
            _ if self.form.is_some() => self.render_form(cx).into_any_element(),
            Selection::History(id) => self.render_history(*id, cx).into_any_element(),
            Selection::Memory(_) => self.render_memory(cx).into_any_element(),
            Selection::Proposal(_) => self.render_proposal(cx).into_any_element(),
            Selection::None => self.render_nothing(cx).into_any_element(),
        }
    }

    fn render_nothing(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let text = if self.memories.is_empty() && self.proposals.is_empty() {
            "Pick a memory to read it here. Writing one takes a title and what is true."
        } else {
            "Pick a memory to read it here."
        };
        div().size_full().flex().items_center().justify_center().p_6().text_sm().text_color(muted).child(text)
    }

    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let heading = match self.form.as_ref().map(|f| f.read(cx).target()) {
            Some(Target::New) | None => "New memory".to_owned(),
            Some(Target::Memory(_)) => "Edit memory".to_owned(),
            Some(Target::Proposal(_)) => "Review proposal".to_owned(),
        };
        let form = self.form.clone();
        v_flex()
            .gap_3()
            .p_4()
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(heading))
                    .child(
                        Button::new("form-close")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
                    ),
            )
            .children(form)
    }
}

/// `1 memory`, `4 memories`.
fn pluralize(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

impl BasePanel for MemoryPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState {
            info: PanelInfo::panel(json!({ "memory": self.project })),
            ..PanelState::new(PANEL_NAME)
        }
    }
}

impl Panel for MemoryPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let project = self.project(cx).map(|p| p.name).unwrap_or_default();
        let title = names::stand_out(format!("Memory · {project}"), &[&project], cx);
        h_flex()
            .gap_2()
            .max_w_56()
            .text_sm()
            .child(Icon::new(IconName::BookOpen).small().text_color(cx.theme().muted_foreground))
            .child(div().min_w_0().truncate().child(title))
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for MemoryPanel {}

impl Focusable for MemoryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MemoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.project(cx).is_none() {
            return div().size_full().into_any_element();
        }
        if !self.enabled(cx) {
            return v_flex()
                .size_full()
                .bg(cx.theme().background)
                .child(self.render_off(cx))
                .into_any_element();
        }
        let scan = self.render_scan(cx).map(IntoElement::into_any_element);
        let status = self.render_status(cx).map(IntoElement::into_any_element);
        v_flex()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(self.render_toolbar(cx))
            .children(scan)
            .children(status)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_list(cx))
                    .child(div().flex_1().min_w_0().min_h_0().child(self.render_body(cx))),
            )
            .into_any_element()
    }
}
