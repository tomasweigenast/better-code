//! A tab to approve the changes of a session, or to send them back.

mod diff;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bc_proto::{
    Before, ChangedFile, Check, FileChange, Flow, Note, NoteKind, Origin, RepoChanges, Request, SessionId,
    Stage,
};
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

use crate::core::{Core, show_error};
use crate::flow_view::{button, check_agent, go_to, go_to_agent};
use crate::menus::flow_menu;
use crate::model::review::{self, Draft};
use crate::model::{self, flow};
use crate::motion;
use crate::prose::prose;
use crate::state_icon::{check_icon, stage_icon};
use crate::workspace::Workspace;
use diff::DiffPane;

pub const PANEL_NAME: &str = "review";
/// With less, a diff covers the rest instead of being beside it.
const BESIDE: f32 = 56.;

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

pub struct ReviewPanel {
    session: SessionId,
    core: Entity<Core>,
    focus: FocusHandle,
    /// The commit message of each repository.
    messages: HashMap<PathBuf, (Entity<TextareaState>, Subscription)>,
    feedback: Entity<TextareaState>,
    /// Whether the user is saying what to change.
    rejecting: bool,
    /// Why the last decision was not possible.
    error: Option<SharedString>,
    /// The findings that show everything they have, by the id of their note.
    open: HashSet<i64>,
    /// The files that the review did not open.
    unread: HashSet<(PathBuf, String)>,
    diff: Option<Entity<DiffPane>>,
    scroll: ScrollHandle,
    anchor: Option<Anchor>,
    _subscriptions: Vec<Subscription>,
}

impl ReviewPanel {
    pub fn new(session: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let feedback = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("What should be different?").auto_grow(2, 8)
        });
        let subscriptions = vec![
            cx.observe_in(&core, window, |this, _, window, cx| {
                this.follow(window, cx);
                cx.notify();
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
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let mut this = Self {
            session,
            core,
            focus,
            messages: HashMap::new(),
            feedback,
            rejecting: false,
            error: None,
            open: HashSet::new(),
            unread: HashSet::new(),
            diff: None,
            scroll: ScrollHandle::new(),
            anchor: None,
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

    pub fn session_id(&self) -> &SessionId {
        &self.session
    }

    fn flow(&self, cx: &App) -> Option<Flow> {
        self.core.read(cx).snapshot.flow(&self.session).filter(|flow| shows(flow)).cloned()
    }

    fn draft(&self, cx: &mut App) -> Option<Draft> {
        let flow = self.flow(cx)?;
        Some(self.core.update(cx, |core, _| core.draft(&flow).clone()))
    }

    /// Whether the project commits at all.
    fn commits(&self, flow: &Flow, cx: &App) -> bool {
        self.core.read(cx).snapshot.project(flow.project).is_some_and(|project| project.config.commit)
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        if let Some(flow) = self.flow(cx) {
            self.core.update(cx, |core, _| change(core.draft(&flow)));
            cx.notify();
        }
    }

    /// Brings what is shown up to date with the approval, which keeps what the
    /// user wrote.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((flow, draft)) = self.flow(cx).zip(self.draft(cx)) else { return };
        self.unread = review::unread(&flow);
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
        let (session, revision) = (flow.session.clone(), flow.revision);
        self.decide(
            &flow,
            Request::Approve { origin: Origin::default(), session, revision, commits },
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
        let (session, revision) = (flow.session.clone(), flow.revision);
        self.decide(&flow, Request::Reject { session, revision, feedback }, window, cx);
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
            cx.new(|cx| DiffPane::new(&flow, root.into(), path.into(), cx).closed_by(panel))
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

    fn render_header(&self, flow: &Flow, cx: &App) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let session = self.core.read(cx).snapshot.session(&flow.session).map(model::label);
        let mut facts: Vec<_> = session.into_iter().collect();
        facts.push(flow::changes(&flow.repos));
        facts.push(flow::checks_result(&flow.checks));
        facts.extend(flow::round(flow));
        let id = flow.session.clone();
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
                        div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(flow::title(flow)),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(facts.join(" · "))),
            )
            .child(button("review-open", &id, "Go to session").ghost().on_click(go_to(id.clone())))
            .child(
                Button::new("review-menu")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("More")
                    .dropdown_menu(move |menu, _, cx| flow_menu(menu, &id, cx)),
            )
    }

    fn render_checks(&self, flow: &Flow, cx: &mut Context<Self>) -> Option<Div> {
        let checks: Vec<_> = flow.checks.iter().map(|check| self.render_check(check, cx)).collect();
        (!checks.is_empty()).then(|| section("Checks", cx).child(boxed(cx).children(checks)))
    }

    fn render_check(&self, check: &Check, cx: &mut Context<Self>) -> AnyElement {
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
                    .children(check_agent(check, cx).map(|agent| {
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

    fn render_repo(
        &self,
        repo: &RepoChanges,
        draft: &Draft,
        commits: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let chosen = draft.has_repo(repo);
        let done = repo.commit.clone();
        let editable = commits && done.is_none();
        let head = h_flex()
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
                        .checked(draft.has_all(repo))
                        .indeterminate(chosen && !draft.has_all(repo))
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
                    .child(div().truncate().child(branch))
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
            });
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
        let message = (editable && chosen).then(|| self.render_message(repo, draft, locked, cx));
        let above = v_flex().gap_3().children(branch).children(made).children(message);
        let has_above =
            editable && chosen || !repo.made.is_empty() || review::branch_traces(repo).count() > 0;
        boxed(cx)
            .child(head)
            .when(has_above, |view| view.child(above.px_3().pt_3().pb_2()))
            .when(done.is_none(), |view| view.child(self.render_files(repo, draft, editable, locked, cx)))
            .into_any_element()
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

    fn render_files(
        &self,
        repo: &RepoChanges,
        draft: &Draft,
        editable: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let (new, old) = flow::files_by_age(repo);
        let mut rows = v_flex().py_1();
        for file in &new {
            rows = rows.child(self.render_file(repo, file, draft, editable, locked, cx));
        }
        if repo.more_files > 0 {
            let text = match editable {
                true => format!("And {} more, which are committed too", flow::count(repo.more_files, "file")),
                false => format!("And {} more", flow::count(repo.more_files, "file")),
            };
            rows = rows.child(div().px_3().py_1().text_sm().text_color(muted).child(text));
        }
        if !old.is_empty() {
            let text = match editable {
                true => "Changed before this task. They stay out unless you choose them.",
                false => "Changed before this task.",
            };
            rows = rows.child(div().px_3().pt_3().pb_1().text_xs().text_color(muted).child(text));
        }
        for file in &old {
            rows = rows.child(self.render_file(repo, file, draft, editable, locked, cx));
        }
        let others: Vec<_> = review::other_traces(repo)
            .map(|other| match &other.place {
                bc_proto::TracePlace::File(path) => trace(path, &other.text, cx),
                _ => trace("A file", &other.text, cx),
            })
            .collect();
        rows.when(!others.is_empty(), |rows| rows.child(v_flex().gap_1().px_3().py_2().children(others)))
    }

    fn render_file(
        &self,
        repo: &RepoChanges,
        file: &ChangedFile,
        draft: &Draft,
        editable: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (letter, change, color) = match file.change {
            FileChange::Added => ("A", "Added", theme.success),
            FileChange::Modified => ("M", "Modified", theme.info),
            FileChange::Deleted => ("D", "Deleted", theme.danger),
        };
        let (root, path) = (repo.root.clone(), file.path.clone());
        let shown = self.diff.as_ref().is_some_and(|diff| diff.read(cx).is_of(&root, &path));
        let (folder, name) = match path.rsplit_once('/') {
            Some((folder, name)) => (Some(format!("{folder}/")), name.to_owned()),
            None => (None, path.clone()),
        };
        let id = format!("{}-{path}", repo.name);
        let traces: Vec<_> =
            review::file_traces(repo, &file.path).map(|text| trace("The file", text, cx)).collect();
        let checkbox = editable.then(|| {
            let (repo_, path) = (repo.clone(), path.clone());
            Checkbox::new(SharedString::from(format!("commit-{id}")))
                .checked(draft.has_repo(repo) && draft.has_file(&repo.root, file))
                .accessibility_label(format!("Commit {path}"))
                .disabled(locked)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    this.change(cx, |draft| draft.choose(&repo_, &path, *on));
                }))
        });
        let partly = (file.before == Before::Partly)
            .then(|| div().flex_shrink_0().text_xs().text_color(theme.warning).child("Partly from before"));
        let unread = self.unread.contains(&(repo.root.clone(), path.clone()));
        let unread =
            unread.then(|| div().flex_shrink_0().text_xs().text_color(theme.warning).child("Not reviewed"));
        let lines = file.lines.map(flow::lines).map(|(added, removed)| {
            h_flex()
                .flex_shrink_0()
                .gap_1()
                .text_xs()
                .children(added.map(|n| div().text_color(theme.success).child(n)))
                .children(removed.map(|n| div().text_color(theme.danger).child(n)))
        });
        let row = h_flex()
            .id(SharedString::from(format!("file-{id}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{path}, {change}{}", if unread.is_some() { ", not reviewed" } else { "" }))
            .aria_selected(shown)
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
            .map(|row| match shown {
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
            .children(self.hold(&repo.root, &file.path))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.show_diff(&root, &path, event.position().y, cx);
            }));
        v_flex()
            .child(h_flex().pl_3().pr_1().gap_1().children(checkbox).child(row))
            .when(!traces.is_empty(), |view| {
                view.child(v_flex().gap_1().pl_12().pr_3().pb_1().children(traces))
            })
    }

    /// Measures the row that has to stay where it was, and moves it back.
    fn hold(&self, root: &Path, path: &str) -> Option<impl IntoElement + use<>> {
        let anchor = self.anchor.as_ref().filter(|anchor| anchor.root == root && anchor.path == path)?;
        let (at, moved, scroll) = (anchor.at.clone(), anchor.moved.clone(), self.scroll.clone());
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            let (now, off) = (bounds.center().y, bounds.center().y - at.get());
            if moved.take() && off.abs() > bounds.size.height {
                scroll.set_offset(scroll.offset() - point(px(0.), off));
                window.on_next_frame(|window, _| window.refresh());
            } else {
                at.set(now);
            }
        };
        Some(canvas(measure, |_, _, _, _| {}).absolute().inset_0())
    }

    fn render_body(&self, flow: &Flow, draft: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let commits = self.commits(flow, cx);
        let locked = flow.stage != Stage::Approval || self.core.read(cx).is_decided(flow);
        let warning = theme.warning;
        let reason = flow.reason.clone().map(|reason| {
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
                .child(div().flex_1().min_w_0().child(reason))
        });
        let text = |title: &'static str, id: &'static str, text: Option<&String>| {
            let text = text.filter(|text| !text.trim().is_empty())?;
            Some(section(title, cx).child(div().text_sm().child(prose(id, text.clone()))))
        };
        let task = text("Task", "task-text", flow.task.as_ref());
        let summary = text("What it did", "summary-text", flow.summary.as_ref());
        let checks = self.render_checks(flow, cx);
        let repos: Vec<_> =
            flow.repos.iter().map(|repo| self.render_repo(repo, draft, commits, locked, cx)).collect();
        let changes = section("Changes", cx);
        let changes = match repos.is_empty() {
            true => changes.child(
                div().text_sm().text_color(cx.theme().muted_foreground).child("There is nothing to commit."),
            ),
            false => changes.child(v_flex().gap_4().children(repos)),
        };
        let column = v_flex()
            .w_full()
            .max_w(rems(56.))
            .px_4()
            .py_4()
            .gap_6()
            .children(reason)
            .children(task)
            .children(summary)
            .children(checks)
            .child(changes);
        div()
            .relative()
            .size_full()
            .child(
                v_flex()
                    .id("review-body")
                    .size_full()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(column.flex_shrink_0()),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }

    fn render_footer(&self, flow: &Flow, draft: &Draft, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let commits = self.commits(flow, cx);
        let busy = flow.stage == Stage::Committing;
        let locked = busy || self.core.read(cx).is_decided(flow);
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
                .children(missing.map(|repo| {
                    let text = format!("The commit in {} has no message", repo.name);
                    div().text_xs().text_color(theme.muted_foreground).child(text)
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

/// A part of the approval, under its name.
fn section(title: &'static str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex().gap_2().child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(title))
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

fn boxed(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex().rounded(theme.radius_lg).border_1().border_color(theme.border).overflow_hidden()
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
        PanelState {
            info: PanelInfo::panel(json!({ "review": self.session })),
            ..PanelState::new(PANEL_NAME)
        }
    }
}

impl Panel for ReviewPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let flow = self.flow(cx);
        h_flex()
            .gap_2()
            .max_w_56()
            .text_sm()
            .children(flow.as_ref().map(|flow| stage_icon(flow.stage, cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .children(flow.as_ref().map(|flow| format!("Review: {}", flow::title(flow)))),
            )
    }

    fn dropdown_menu(&mut self, menu: PopupMenu, _: &mut Window, cx: &mut Context<Self>) -> PopupMenu {
        flow_menu(menu, &self.session, cx)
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
        let view = v_flex().size_full().track_focus(&self.focus).bg(cx.theme().background);
        let Some((flow, draft)) = self.flow(cx).zip(self.draft(cx)) else { return view };
        let (header, footer) = (self.render_header(&flow, cx), self.render_footer(&flow, &draft, cx));
        let decision = |body: AnyElement, footer: AnyElement| {
            v_flex().size_full().child(div().flex_1().min_h_0().child(body)).child(footer)
        };
        let Some(diff) = self.diff.clone() else {
            let body = self.render_body(&flow, &draft, cx);
            return view
                .child(header)
                .child(div().flex_1().min_h_0().child(decision(body, footer.into_any_element())));
        };
        let panel = cx.entity().downgrade();
        let beside = container_query(move |size, window, cx| {
            let rem = window.rem_size();
            if size.width < rems(BESIDE).to_pixels(rem) {
                return diff.into_any_element();
            }
            // Fails when the tab is closing.
            let body = panel.update(cx, |this, cx| this.render_body(&flow, &draft, cx)).ok();
            let decision = body.map(|body| decision(body, footer.into_any_element()));
            h_resizable("review-diff")
                .child(resizable_panel().size_range(rems(24.).to_pixels(rem)..Pixels::MAX).children(decision))
                .child(resizable_panel().size_range(rems(24.).to_pixels(rem)..Pixels::MAX).child(diff))
                .into_any_element()
        });
        view.child(header).child(div().flex_1().min_h_0().child(beside))
    }
}
