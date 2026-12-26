//! A tab to approve the changes of a session, or to send them back.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bc_proto::{Before, Flow, FlowId, Origin, RepoChanges, Request, Snapshot, Stage};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::input::{Escape, InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::checks_view::ChecksView;
use crate::core::{Core, show_error};
use crate::diff_pane::DiffPane;
use crate::flow_view::{
    button, change_look, check_again_as, dismissed_section, go_to_owner_of, lines_changed, section,
};
use crate::menus::flow_menu;
use crate::model::review::{self, Draft};
use crate::model::{self, flow, plan};
use crate::motion;
use crate::names;
use crate::prose::prose;
use crate::review_focus;
use crate::sizes;
use crate::state_icon::stage_icon;
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "review";
/// With less, a diff covers the rest instead of being beside it.
const BESIDE: f32 = 56.;
/// The rows that are built beyond the ones in view, so that a scroll finds them built.
const OVERDRAW: Pixels = px(400.);

/// Whether there is something to review.
pub fn shows(flow: &Flow) -> bool {
    matches!(flow.stage, Stage::Approval | Stage::Committing)
}

/// The row of the file whose diff was opened last. It stays in its place when
/// the column changes its width, and with it the height of what is above.
struct Anchor {
    root: PathBuf,
    path: String,
    /// Its middle, in the window.
    at: Rc<Cell<Pixels>>,
    /// Whether the width just changed.
    moved: Rc<Cell<bool>>,
}

/// What the rows are worked out from: all that the render reads from the
/// core and from the draft. A change of anything else does not draw the panel.
#[derive(Clone, PartialEq)]
struct Inputs {
    flow: Flow,
    draft: Draft,
    title: String,
    whose: String,
    /// Whether the project commits at all.
    commits: bool,
    decided: bool,
    stale: bool,
    plan_known: bool,
}

/// What is shown, worked out from the inputs once for each change of them.
struct Shown {
    inputs: Inputs,
    repos: Vec<RepoState>,
    rows: Vec<Row>,
}

/// What the draft says about a repository, so that a row does not ask for it again.
struct RepoState {
    /// Whether something of it is committed.
    chosen: bool,
    /// Whether all that is listed is committed.
    all: bool,
    /// Whether each file is committed, by its place in the repository.
    files: Vec<bool>,
    editable: bool,
    has_above: bool,
}

/// One row of the list. The rows are the parts of the column, in order.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// The space above the first section.
    Space,
    Reason,
    /// What a human has to look at.
    LookAt,
    Task,
    Summary,
    Dismissed,
    Checks,
    /// The title of the changes.
    Changes,
    NoChanges,
    /// A part of the box of a repository.
    Part(Part),
    /// The space below a box, and at the end of the column.
    Gap,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Part {
    repo: usize,
    kind: Kind,
    /// Whether it is the first and the last of the box, which has its border.
    top: bool,
    bottom: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Head,
    Above,
    /// The space above and below the files.
    Pad,
    /// A file, by its place in the repository.
    File(usize),
    More,
    Old,
    Others,
}

impl Shown {
    fn new(inputs: Inputs) -> Self {
        let commits = inputs.commits;
        let repos: Vec<RepoState> =
            inputs.flow.repos.iter().map(|repo| RepoState::new(repo, &inputs.draft, commits)).collect();
        let rows = rows(&inputs.flow, &repos);
        Self { inputs, repos, rows }
    }

    fn locked(&self) -> bool {
        self.inputs.flow.stage != Stage::Approval || self.inputs.decided
    }
}

impl RepoState {
    fn new(repo: &RepoChanges, draft: &Draft, commits: bool) -> Self {
        let chosen = draft.has_repo(repo);
        let editable = commits && repo.commit.is_none();
        let files = repo.files.iter().map(|file| draft.has_file(&repo.root, file)).collect();
        let has_above =
            editable && chosen || !repo.made.is_empty() || review::branch_traces(repo).next().is_some();
        Self { chosen, all: draft.has_all(repo), files, editable, has_above }
    }
}

/// The rows of the column, in the order in which it shows them.
fn rows(flow: &Flow, repos: &[RepoState]) -> Vec<Row> {
    let has_text = |text: &Option<String>| text.as_ref().is_some_and(|text| !text.trim().is_empty());
    let mut rows = vec![Row::Space];
    if flow.reason.is_some() {
        rows.push(Row::Reason);
    }
    if has_text(&flow.review) {
        rows.push(Row::LookAt);
    }
    if has_text(&flow.task) {
        rows.push(Row::Task);
    }
    if has_text(&flow.summary) {
        rows.push(Row::Summary);
    }
    if !flow.dismissed.is_empty() {
        rows.push(Row::Dismissed);
    }
    if !flow.checks.is_empty() {
        rows.push(Row::Checks);
    }
    rows.push(Row::Changes);
    if flow.repos.is_empty() {
        rows.extend([Row::NoChanges, Row::Gap]);
    }
    for (index, (repo, state)) in flow.repos.iter().zip(repos).enumerate() {
        let mut kinds = vec![Kind::Head];
        if state.has_above {
            kinds.push(Kind::Above);
        }
        if repo.commit.is_none() {
            kinds.push(Kind::Pad);
            let (new, old): (Vec<usize>, Vec<usize>) =
                (0..repo.files.len()).partition(|&file| repo.files[file].before != Before::Yes);
            kinds.extend(new.into_iter().map(Kind::File));
            if repo.more_files > 0 {
                kinds.push(Kind::More);
            }
            if !old.is_empty() {
                kinds.push(Kind::Old);
            }
            kinds.extend(old.into_iter().map(Kind::File));
            if review::other_traces(repo).next().is_some() {
                kinds.push(Kind::Others);
            }
            kinds.push(Kind::Pad);
        }
        let last = kinds.len() - 1;
        rows.extend(
            kinds
                .into_iter()
                .enumerate()
                .map(|(at, kind)| Row::Part(Part { repo: index, kind, top: at == 0, bottom: at == last })),
        );
        rows.push(Row::Gap);
    }
    rows
}

/// Which of the old rows are replaced, and by how many. Only those that differ:
/// replacing the ones in view would scroll the list to its beginning.
fn changed_rows(old: &[Row], new: &[Row]) -> Option<(Range<usize>, usize)> {
    let same = |pair: &(&Row, &Row)| pair.0 == pair.1;
    let start = old.iter().zip(new).take_while(same).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(same).count();
    let (replaced, by) = (start..old.len() - end, new.len() - end - start);
    (!replaced.is_empty() || by > 0).then_some((replaced, by))
}

pub struct ReviewPanel {
    id: FlowId,
    core: Entity<Core>,
    focus: FocusHandle,
    /// The commit message of each repository.
    messages: HashMap<PathBuf, (Entity<TextareaState>, Subscription)>,
    feedback: Entity<TextareaState>,
    /// Whether the user is saying what to change.
    rejecting: bool,
    /// Why the last decision was not possible.
    error: Option<SharedString>,
    checks: Entity<ChecksView>,
    /// The files that the review did not open.
    unread: HashSet<(PathBuf, String)>,
    diff: Option<Entity<DiffPane>>,
    anchor: Option<Anchor>,
    /// What is shown. None when the approval is not there.
    shown: Option<Rc<Shown>>,
    /// The rows of the changes that are built when they are in view.
    list: ListState,
    #[cfg(test)]
    pub draws: usize,
    #[cfg(test)]
    pub rows_built: usize,
    _subscriptions: Vec<Subscription>,
}

impl ReviewPanel {
    pub fn new(id: FlowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let feedback = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("What should be different?").auto_grow(2, 8)
        });
        let subscriptions = vec![
            // Only what is shown draws the panel again: most events of the core are about other work.
            cx.observe_in(&core, window, |this, _, window, cx| {
                if this.follow(window, cx) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&feedback, window, |this, text, event, window, cx| match event {
                InputEvent::Change => {
                    let text = text.read(cx).value().to_string();
                    this.change(cx, |draft| draft.feedback = text);
                }
                InputEvent::PressEnter { secondary: true, .. } => this.reject(window, cx),
                _ => {}
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                // In a window of its own it is not a tab of the main one.
                if !Workspace::is_main(window, cx) {
                    return;
                }
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let checks = cx.new(|cx| ChecksView::new(id.clone(), cx));
        let mut this = Self {
            id,
            core,
            focus,
            messages: HashMap::new(),
            feedback,
            rejecting: false,
            error: None,
            checks,
            unread: HashSet::new(),
            diff: None,
            anchor: None,
            shown: None,
            list: ListState::new(0, ListAlignment::Top, OVERDRAW),
            #[cfg(test)]
            draws: 0,
            #[cfg(test)]
            rows_built: 0,
            _subscriptions: subscriptions,
        };
        this.follow(window, cx);
        // What was written before the tab was closed.
        if let Some(draft) = this.draft(cx).filter(|draft| !draft.feedback.is_empty()) {
            this.rejecting = true;
            this.feedback.update(cx, |text, cx| text.set_value(draft.feedback, window, cx));
        }
        this
    }

    pub fn flow_id(&self) -> &FlowId {
        &self.id
    }

    /// Whether Escape belongs to what is open in the review (a diff, or the
    /// text of a send back) rather than to the window.
    pub fn wants_escape(&self) -> bool {
        self.rejecting || self.diff.is_some()
    }

    /// The first row in view.
    #[cfg(test)]
    pub fn first_row(&self) -> usize {
        self.list.logical_scroll_top().item_ix
    }

    /// How many rows the changes have, in all.
    #[cfg(test)]
    pub fn rows_total(&self) -> usize {
        self.shown.as_ref().map_or(0, |shown| shown.rows.len())
    }

    fn flow(&self, cx: &App) -> Option<Flow> {
        self.core.read(cx).snapshot.flow(&self.id).filter(|flow| shows(flow)).cloned()
    }

    fn draft(&self, cx: &mut App) -> Option<Draft> {
        let flow = self.flow(cx)?;
        Some(self.core.update(cx, |core, _| core.draft(&flow).clone()))
    }

    /// Whether the project commits at all.
    fn commits(&self, flow: &Flow, cx: &App) -> bool {
        self.core.read(cx).snapshot.project(flow.project).is_some_and(|project| project.config.commit)
    }

    /// What the rows are worked out from now.
    fn inputs(&self, cx: &mut App) -> Option<Inputs> {
        let (flow, draft) = self.flow(cx).zip(self.draft(cx))?;
        let core = self.core.read(cx);
        let snapshot = &core.snapshot;
        Some(Inputs {
            title: title(snapshot, &flow),
            whose: model::flow_whose(snapshot, &flow),
            commits: snapshot.project(flow.project).is_some_and(|project| project.config.commit),
            decided: core.is_decided(&flow),
            stale: core.stale(),
            plan_known: flow.plan.as_ref().is_some_and(|plan| snapshot.plan(&plan.plan).is_some()),
            flow,
            draft,
        })
    }

    /// Works out what is shown again, if what it is worked out from changed.
    /// Returns whether it did, which is when the panel is drawn again.
    fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        let inputs = self.inputs(cx);
        if self.shown.as_ref().map(|shown| &shown.inputs) == inputs.as_ref() {
            return false;
        }
        let shown = inputs.map(|inputs| Rc::new(Shown::new(inputs)));
        self.unread = shown.as_ref().map(|shown| review::unread(&shown.inputs.flow)).unwrap_or_default();
        let before = std::mem::replace(&mut self.shown, shown);
        let rows = |shown: &Option<Rc<Shown>>| shown.as_ref().map(|s| s.rows.clone()).unwrap_or_default();
        if let Some((old, new)) = changed_rows(&rows(&before), &rows(&self.shown)) {
            self.list.splice(old, new);
        }
        // Any row may have another height now.
        self.list.remeasure();
        true
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        if let Some(flow) = self.flow(cx) {
            self.core.update(cx, |core, _| change(core.draft(&flow)));
            self.refresh(cx);
            cx.notify();
        }
    }

    /// Brings what is shown up to date with the approval, which keeps what the
    /// user wrote. Returns whether what is shown changed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((flow, draft)) = self.flow(cx).zip(self.draft(cx)) {
            self.messages.retain(|root, _| flow.repos.iter().any(|repo| repo.root == *root));
            for repo in &flow.repos {
                let message = draft.message(&repo.root).to_owned();
                match self.messages.get(&repo.root) {
                    Some((text, _)) if text.read(cx).value() != message => {
                        text.clone().update(cx, |text, cx| text.set_value(message, window, cx));
                    }
                    Some(_) => {}
                    None => self.add_message(repo.root.clone(), message, window, cx),
                }
            }
            if let Some(diff) = &self.diff {
                diff.update(cx, |diff, cx| diff.follow(&flow, cx));
                if !diff.read(cx).is_in(&flow) {
                    self.diff = None;
                }
            }
        }
        self.refresh(cx)
    }

    fn add_message(&mut self, root: PathBuf, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Commit message")
                .auto_grow(2, 14)
                .default_value(message)
        });
        let of = root.clone();
        let subscription = cx.subscribe(&text, move |this, text, event, cx| {
            if matches!(event, InputEvent::Change) {
                let message = text.read(cx).value().to_string();
                this.change(cx, |draft| draft.set_message(&of, message));
            }
        });
        self.messages.insert(root, (text, subscription));
    }

    fn decide(&mut self, flow: &Flow, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let panel = cx.entity().downgrade();
        Core::decide(flow, request, window, cx, move |e, window, cx| {
            let shown = panel.update(cx, |this, cx| {
                this.error = Some(format!("{e:#}").into());
                cx.notify();
            });
            if shown.is_err() {
                show_error(&e, window, cx);
            }
        });
        cx.notify();
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((flow, draft)) = self.flow(cx).zip(self.draft(cx)) else { return };
        let commits = if self.commits(&flow, cx) { draft.commits(&flow) } else { vec![] };
        let (session, revision) = (flow.id.clone(), flow.revision);
        self.decide(
            &flow,
            Request::Approve { origin: Origin::default(), flow: session, revision, commits },
            window,
            cx,
        );
    }

    fn reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((flow, draft)) = self.flow(cx).zip(self.draft(cx)) else { return };
        let feedback = draft.feedback.trim().to_owned();
        if flow.stage != Stage::Approval || feedback.is_empty() {
            return;
        }
        let (session, revision) = (flow.id.clone(), flow.revision);
        self.decide(&flow, Request::Reject { flow: session, revision, feedback }, window, cx);
    }

    fn set_rejecting(&mut self, rejecting: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rejecting = rejecting;
        match rejecting {
            true => self.feedback.update(cx, |text, cx| text.focus(window, cx)),
            false => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    fn show_diff(&mut self, root: &Path, path: &str, at: Pixels, cx: &mut Context<Self>) {
        let Some(flow) = self.flow(cx) else { return };
        self.anchor = Some(Anchor {
            root: root.into(),
            path: path.into(),
            at: Rc::new(Cell::new(at)),
            moved: Rc::new(Cell::new(true)),
        });
        let same = self.diff.as_ref().is_some_and(|diff| diff.read(cx).is_of(root, path));
        self.diff = (!same).then(|| {
            let panel = cx.entity().downgrade();
            cx.new(|cx| {
                DiffPane::new(&flow, root.into(), path.into(), cx).on_close(move |window, cx| {
                    // Fails when the tab was closed.
                    let _ = panel.update(cx, |panel, cx| panel.close_diff(window, cx));
                })
            })
        });
        cx.notify();
    }

    fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff = None;
        if let Some(anchor) = &self.anchor {
            anchor.moved.set(true);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn render_header(&self, shown: &Shown, cx: &App) -> impl IntoElement + use<> {
        let (flow, muted) = (&shown.inputs.flow, cx.theme().muted_foreground);
        let mut facts =
            vec![shown.inputs.whose.clone(), flow::changes(&flow.repos), flow::checks_result(&flow.checks)];
        facts.extend(flow::round(flow));
        let id = flow.id.clone();
        h_flex()
            .flex_shrink_0()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(stage_icon(flow.stage, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(shown.inputs.title.clone()),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(names::stand_out(
                        facts.join(" · "),
                        &names::of_changes(&flow.repos),
                        cx,
                    ))),
            )
            .children(go_to_owner_of(
                "review-open",
                flow.session.as_ref(),
                flow.plan.as_ref().filter(|_| shown.inputs.plan_known),
            ))
            .child(
                Button::new("review-menu")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("More")
                    .dropdown_menu(move |menu, _, cx| flow_menu(menu, &id, cx)),
            )
    }

    /// The row of the box of a repository that has its name, its branch and its count.
    fn render_head(&self, shown: &Shown, index: usize, cx: &mut Context<Self>) -> Div {
        let (repo, state) = (&shown.inputs.flow.repos[index], &shown.repos[index]);
        let muted = cx.theme().muted_foreground;
        let done = repo.commit.clone();
        let (editable, locked) = (state.editable, shown.locked());
        h_flex()
            .gap_2()
            .px_3()
            .min_h_10()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .when(editable, |head| {
                let change = {
                    let repo = repo.clone();
                    cx.listener(move |this, on: &bool, _, cx| {
                        this.change(cx, |draft| draft.set_repo(&repo, *on));
                    })
                };
                head.child(
                    Checkbox::new(SharedString::from(format!("repo-{}", repo.name)))
                        .checked(state.all)
                        .indeterminate(state.chosen && !state.all)
                        .accessibility_label(format!("Commit in {}", repo.name))
                        .disabled(locked)
                        .on_change(change),
                )
            })
            .child(div().font_weight(FontWeight::SEMIBOLD).child(repo.name.clone()))
            .children(repo.branch.clone().map(|branch| {
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .text_color(muted)
                    .child(Icon::new(IconName::GitBranch).small())
                    .child(div().truncate().child(names::stand_out(branch.clone(), &[&branch], cx)))
            }))
            .child(div().flex_1())
            .child(match &done {
                Some(commit) => h_flex()
                    .gap_1()
                    .child(Icon::new(IconName::CircleCheck).small().text_color(cx.theme().success))
                    .child(format!("Committed {}", commit.chars().take(8).collect::<String>())),
                None => {
                    div().text_color(muted).child(flow::count(repo.files.len() + repo.more_files, "file"))
                }
            })
    }

    /// What is said above the files of a repository: its branch, its commits and its message.
    fn render_above(&self, shown: &Shown, index: usize, cx: &mut Context<Self>) -> Div {
        let (repo, state) = (&shown.inputs.flow.repos[index], &shown.repos[index]);
        let (draft, locked, muted) = (&shown.inputs.draft, shown.locked(), cx.theme().muted_foreground);
        let branch =
            review::branch_traces(repo).map(|text| trace("The branch", text, cx)).collect::<Vec<_>>();
        let made = (!repo.made.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .text_sm()
                .child(div().text_color(muted).child(match repo.made.len() {
                    1 => "The session already made a commit:".to_owned(),
                    n => format!("The session already made {n} commits:"),
                }))
                .children(repo.made.iter().map(|made| {
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::GitCommitHorizontal).small().text_color(muted))
                        .child(div().min_w_0().truncate().child(made.clone()))
                }))
        });
        let message = (state.editable && state.chosen).then(|| self.render_message(repo, draft, locked, cx));
        v_flex().gap_3().px_3().pt_3().pb_2().children(branch).children(made).children(message)
    }

    fn render_message(
        &self,
        repo: &RepoChanges,
        draft: &Draft,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let message = draft.message(&repo.root);
        let text = self.messages.get(&repo.root).map(|(text, _)| {
            Textarea::new(text).aria_label(format!("Commit message for {}", repo.name)).disabled(locked)
        });
        let newer = draft.has_newer(repo).then(|| {
            let of = repo.clone();
            let take = cx.listener(move |this, _, window, cx| {
                this.change(cx, |draft| draft.use_proposed(&of));
                this.follow(window, cx);
            });
            v_flex()
                .gap_1()
                .p_2()
                .rounded(theme.radius)
                .bg(theme.muted)
                .text_sm()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_color(theme.muted_foreground)
                                .child("There is another proposal. Yours was kept."),
                        )
                        .child(button("use-proposed", &repo.name, "Use the new one").xsmall().on_click(take)),
                )
                .child(div().line_clamp(6).child(repo.message.clone()))
        });
        let traces: Vec<_> =
            review::message_traces(repo, message).map(|text| trace("The message", text, cx)).collect();
        let empty = message
            .trim()
            .is_empty()
            .then(|| div().text_xs().text_color(theme.danger).child("A commit needs a message"));
        v_flex()
            .gap_2()
            .child(
                div().id(SharedString::from(format!("message-{}", repo.name))).test_support().children(text),
            )
            .children(empty)
            .children(traces)
            .children(newer)
    }

    /// One file of a repository: its row, and what tells of it.
    fn render_file(&self, shown: &Shown, index: usize, file: usize, cx: &mut Context<Self>) -> AnyElement {
        let (repo, file_change) =
            (&shown.inputs.flow.repos[index], &shown.inputs.flow.repos[index].files[file]);
        let state = &shown.repos[index];
        let locked = shown.locked();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (letter, change, color) = change_look(file_change.change, cx);
        let (root, path) = (repo.root.clone(), file_change.path.clone());
        let shown_diff = self.diff.as_ref().is_some_and(|diff| diff.read(cx).is_of(&root, &path));
        let (folder, name) = match path.rsplit_once('/') {
            Some((folder, name)) => (Some(format!("{folder}/")), name.to_owned()),
            None => (None, path.clone()),
        };
        let id = format!("{}-{path}", repo.name);
        let traces: Vec<_> =
            review::file_traces(repo, &file_change.path).map(|text| trace("The file", text, cx)).collect();
        let checkbox = state.editable.then(|| {
            let (repo_, path) = (repo.clone(), path.clone());
            Checkbox::new(SharedString::from(format!("commit-{id}")))
                .checked(state.chosen && state.files[file])
                .accessibility_label(format!("Commit {path}"))
                .disabled(locked)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    this.change(cx, |draft| draft.choose(&repo_, &path, *on));
                }))
        });
        let partly = (file_change.before == Before::Partly)
            .then(|| div().flex_shrink_0().text_xs().text_color(theme.warning).child("Partly from before"));
        let unread = self.unread.contains(&(repo.root.clone(), file_change.path.clone()));
        let unread =
            unread.then(|| div().flex_shrink_0().text_xs().text_color(theme.warning).child("Not reviewed"));
        let lines = lines_changed(file_change, cx);
        let row = h_flex()
            .id(SharedString::from(format!("file-{id}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{path}, {change}{}", if unread.is_some() { ", not reviewed" } else { "" }))
            .aria_selected(shown_diff)
            .tab_index(0)
            .relative()
            .flex_1()
            .min_w_0()
            .h_7()
            .gap_2()
            .px_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|s| s.border_color(theme.ring))
            .map(|row| match shown_diff {
                true => row.bg(theme.accent),
                false => row.hover(|s| s.bg(theme.list_hover)),
            })
            .text_sm()
            .child(div().flex_shrink_0().w_4().text_xs().text_color(color).child(letter))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .children(folder.map(|folder| div().min_w_0().truncate().text_color(muted).child(folder)))
                    .child(div().flex_shrink_0().child(name)),
            )
            .children(unread)
            .children(partly)
            .children(lines)
            .children(self.hold(&repo.root, &file_change.path))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.show_diff(&root, &path, event.position().y, cx);
            }));
        v_flex()
            .child(h_flex().pl_3().pr_1().gap_1().children(checkbox).child(row))
            .when(!traces.is_empty(), |view| {
                view.child(v_flex().gap_1().pl_12().pr_3().pb_1().children(traces))
            })
            .into_any_element()
    }

    /// Measures the row that has to stay where it was, and moves it back.
    fn hold(&self, root: &Path, path: &str) -> Option<impl IntoElement + use<>> {
        let anchor = self.anchor.as_ref().filter(|anchor| anchor.root == root && anchor.path == path)?;
        let (at, moved, items) = (anchor.at.clone(), anchor.moved.clone(), self.list.clone());
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let (now, off) = (bounds.center().y, bounds.center().y - at.get());
            if moved.take() && off.abs() > bounds.size.height {
                // The list is in the middle of drawing here: it moves in the next frame.
                window.on_next_frame(move |window, _| {
                    items.scroll_by(off);
                    window.refresh();
                });
            } else {
                at.set(now);
            }
        };
        Some(canvas(measure, |_, _, _, _| {}).absolute().inset_0())
    }

    /// A part of the box of a repository, with its border.
    fn render_part(&self, shown: &Shown, part: Part, cx: &mut Context<Self>) -> AnyElement {
        let (repo, state) = (&shown.inputs.flow.repos[part.repo], &shown.repos[part.repo]);
        let muted = cx.theme().muted_foreground;
        let (border, radius) = (cx.theme().border, cx.theme().radius_lg);
        let content = match part.kind {
            Kind::Head => self.render_head(shown, part.repo, cx).into_any_element(),
            Kind::Above => self.render_above(shown, part.repo, cx).into_any_element(),
            Kind::Pad => div().h_1().into_any_element(),
            Kind::File(file) => self.render_file(shown, part.repo, file, cx),
            Kind::More => {
                let text = match state.editable {
                    true => {
                        format!("And {} more, which are committed too", flow::count(repo.more_files, "file"))
                    }
                    false => format!("And {} more", flow::count(repo.more_files, "file")),
                };
                div().px_3().py_1().text_sm().text_color(muted).child(text).into_any_element()
            }
            Kind::Old => {
                let text = match state.editable {
                    true => "Changed before this task. They stay out unless you choose them.",
                    false => "Changed before this task.",
                };
                div().px_3().pt_3().pb_1().text_xs().text_color(muted).child(text).into_any_element()
            }
            Kind::Others => {
                let others: Vec<_> = review::other_traces(repo)
                    .map(|other| match &other.place {
                        bc_proto::TracePlace::File(path) => trace(path, &other.text, cx),
                        _ => trace("A file", &other.text, cx),
                    })
                    .collect();
                v_flex().gap_1().px_3().py_2().children(others).into_any_element()
            }
        };
        let mut frame = v_flex().overflow_hidden().border_l_1().border_r_1().border_color(border);
        if part.top {
            frame = frame.border_t_1().rounded_t(radius);
        }
        if part.bottom {
            frame = frame.border_b_1().rounded_b(radius);
        }
        div().w_full().max_w(rems(56.)).px_4().child(frame.child(content)).into_any_element()
    }

    /// The list of the changes, with a row for each part of the column.
    fn render_changes(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows =
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)));
        div()
            .id("review-body")
            .test_support()
            .relative()
            .size_full()
            .child(rows.size_full())
            .vertical_scrollbar(&self.list)
            .into_any_element()
    }

    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        {
            self.rows_built += 1;
        }
        let Some(shown) = self.shown.clone() else { return div().into_any_element() };
        let Some(row) = shown.rows.get(ix).copied() else { return div().into_any_element() };
        let column = || div().w_full().max_w(rems(56.)).px_4();
        let muted = cx.theme().muted_foreground;
        let flow = &shown.inputs.flow;
        match row {
            Row::Space | Row::Gap => div().h_4().into_any_element(),
            Row::Reason => column().pb_6().children(reason_box(flow, cx)).into_any_element(),
            Row::LookAt => column().pb_6().children(review_focus::look_at(flow, cx)).into_any_element(),
            Row::Task => column()
                .pb_6()
                .children(text_section("Task", "task-text", flow.task.as_ref(), cx))
                .into_any_element(),
            Row::Summary => column().pb_6().children(review_focus::summary(flow, cx)).into_any_element(),
            Row::Dismissed => column().pb_6().children(dismissed_section(flow, cx)).into_any_element(),
            Row::Checks => {
                column().pb_6().child(section("Checks", cx).child(self.checks.clone())).into_any_element()
            }
            Row::Changes => column().pb_2().child(section("Changes", cx)).into_any_element(),
            Row::NoChanges => column()
                .child(div().text_sm().text_color(muted).child("There is nothing to commit."))
                .into_any_element(),
            Row::Part(part) => self.render_part(&shown, part, cx),
        }
    }

    fn render_footer(&self, shown: &Shown, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (flow, draft) = (&shown.inputs.flow, &shown.inputs.draft);
        let commits = shown.inputs.commits;
        let busy = flow.stage == Stage::Committing;
        let locked = busy || shown.inputs.decided;
        let missing = draft.missing(flow).filter(|_| commits);
        let error = self.error.clone().map(|error| {
            let line = h_flex()
                .id("review-error")
                .test_support()
                .aria_label(error.clone())
                .items_start()
                .gap_2()
                .text_sm()
                .text_color(theme.danger)
                .child(Icon::new(IconName::CircleX).small().mt(rems(0.2)))
                .child(div().flex_1().min_w_0().child(error.clone()));
            motion::fade_in(error, line, cx)
        });
        let buttons = h_flex().gap_2();
        let buttons = match self.rejecting && !busy {
            false => buttons
                .child(
                    Button::new("approve")
                        .small()
                        .primary()
                        .label(if busy { "Committing…".into() } else { draft.action(flow, commits) })
                        .loading(locked)
                        .disabled(locked || missing.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.approve(window, cx))),
                )
                .child(
                    Button::new("reject")
                        .small()
                        .label("Send back…")
                        .tooltip("Tell the session what to change")
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, window, cx| this.set_rejecting(true, window, cx))),
                )
                .children(
                    check_again_as(flow, "review", shown.inputs.stale, shown.inputs.decided)
                        .filter(|_| !busy),
                )
                .children(missing.map(|repo| {
                    let text = format!("The commit in {} has no message", repo.name);
                    div().text_xs().text_color(theme.muted_foreground).child(names::stand_out(
                        text,
                        &[&repo.name],
                        cx,
                    ))
                })),
            true => buttons
                .child(
                    Button::new("send-back")
                        .small()
                        .primary()
                        .label("Send back")
                        .loading(locked)
                        .disabled(locked || draft.feedback.trim().is_empty())
                        .on_click(cx.listener(|this, _, window, cx| this.reject(window, cx))),
                )
                .child(
                    Button::new("cancel-reject")
                        .small()
                        .ghost()
                        .label("Cancel")
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, window, cx| this.set_rejecting(false, window, cx))),
                ),
        };
        let feedback = (self.rejecting && !busy).then(|| {
            let text = Textarea::new(&self.feedback).aria_label("What to change").disabled(locked);
            let text = div()
                .id("feedback")
                .test_support()
                .max_w(rems(56.))
                .on_action(cx.listener(|this, _: &Escape, window, cx| this.set_rejecting(false, window, cx)))
                .child(text);
            motion::fade_in("rejecting", text, cx)
        });
        v_flex()
            .flex_shrink_0()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .children(error)
            .children(feedback)
            .child(buttons)
    }
}

/// The reason why the work waits, in a box of its own.
fn reason_box(flow: &Flow, cx: &App) -> Option<impl IntoElement + use<>> {
    let reason = flow.reason.clone()?;
    let theme = cx.theme();
    let warning = theme.warning;
    Some(
        h_flex()
            .id("reason")
            .test_support()
            .aria_label(reason.clone())
            .items_start()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(warning.opacity(0.4))
            .bg(warning.opacity(0.08))
            .text_sm()
            .child(Icon::new(IconName::TriangleAlert).small().text_color(warning).mt(rems(0.2)))
            .child(div().flex_1().min_w_0().child(reason)),
    )
}

/// A section that is a text written by an agent, when there is one.
fn text_section(title: &'static str, id: &'static str, text: Option<&String>, cx: &App) -> Option<Div> {
    let text = text.filter(|text| !text.trim().is_empty())?;
    Some(section(title, cx).child(div().text_sm().child(prose(id, text.clone()))))
}

/// Something that would tell others how the change was made.
fn trace(place: &str, text: &str, cx: &App) -> Div {
    let warning = cx.theme().warning;
    h_flex()
        .items_start()
        .gap_2()
        .text_xs()
        .child(Icon::new(IconName::Eye).xsmall().text_color(warning).mt(rems(0.15)))
        .child(div().flex_1().min_w_0().child(format!("{place} tells that an agent did this: “{text}”")))
}

impl BasePanel for ReviewPanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState { info: PanelInfo::panel(json!({ "review": self.id })), ..PanelState::new(PANEL_NAME) }
    }
}

/// What the work is called, by itself or in its plan.
pub(crate) fn title(snapshot: &Snapshot, flow: &Flow) -> String {
    match &flow.plan {
        Some(of) => plan::work_title(snapshot, of),
        None => flow::title(flow),
    }
}

impl Panel for ReviewPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let flow = self.flow(cx);
        let snapshot = &self.core.read(cx).snapshot;
        let title = flow.as_ref().map(|flow| format!("Review: {}", title(snapshot, flow)));
        h_flex()
            .gap_2()
            .max_w_56()
            .text_sm()
            .children(flow.as_ref().map(|flow| stage_icon(flow.stage, cx)))
            .child(div().min_w_0().truncate().children(title))
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        flow_menu(menu, &self.id, cx)
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for ReviewPanel {}

impl Focusable for ReviewPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ReviewPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.draws += 1;
        }
        let view = v_flex().size_full().track_focus(&self.focus).bg(cx.theme().background);
        let Some(shown) = self.shown.clone() else { return view };
        let (header, footer) = (self.render_header(&shown, cx), self.render_footer(&shown, cx));
        let body = self.render_changes(cx);
        let decision = |body: AnyElement, footer: AnyElement| {
            v_flex().size_full().child(div().flex_1().min_h_0().child(body)).child(footer)
        };
        let Some(diff) = self.diff.clone() else {
            return view
                .child(header)
                .child(div().flex_1().min_h_0().child(decision(body, footer.into_any_element())));
        };
        let beside = container_query(move |size, window, cx| {
            let rem = window.rem_size();
            if size.width < rems(BESIDE).to_pixels(rem) {
                return diff.into_any_element();
            }
            let limits = rems(24.).to_pixels(rem)..Pixels::MAX;
            let first =
                resizable_panel().size_range(limits.clone()).child(decision(body, footer.into_any_element()));
            // One that was left in a wider window leaves room for the diff.
            let fits = limits.start..size.width - limits.start;
            let first = match sizes::divider(sizes::REVIEW_DIFF, fits, cx) {
                Some(size) => first.size(size),
                None => first,
            };
            h_resizable("review-diff")
                .on_resize(|state, _, cx| sizes::resized(state, sizes::REVIEW_DIFF, cx))
                .child(first)
                .child(resizable_panel().size_range(limits).child(diff))
                .into_any_element()
        });
        view.child(header).child(div().flex_1().min_h_0().child(beside))
    }
}
