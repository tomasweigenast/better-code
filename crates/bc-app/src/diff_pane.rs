//! What changed in a file.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use bc_proto::{Flow, FlowId, PlanRef, Reply, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::diff::{Diff, DiffFile, DiffParseOptions, DiffState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::motion;

enum Content {
    Reading,
    Files(Entity<DiffState>),
    /// A patch in a form that is not known, as it is.
    Text(String),
    Nothing(SharedString),
}

/// Whose changes they are.
#[derive(Clone)]
enum Source {
    Flow(FlowId),
    /// A stage of a plan, in the repository with this name.
    Stage(PlanRef, String),
}

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct DiffPane {
    source: Source,
    root: PathBuf,
    path: String,
    /// The approval that it was read for.
    revision: u64,
    content: Content,
    on_close: OnClose,
    _reading: Task<()>,
}

/// The files of a patch, if it is one.
fn parse(patch: &str) -> Option<Vec<DiffFile>> {
    let files = DiffFile::parse_with(patch, DiffParseOptions::new().truncated_hunks(true)).ok()?;
    (!files.is_empty()).then_some(files)
}

impl DiffPane {
    /// What waits for approval.
    pub fn new(flow: &Flow, root: PathBuf, path: String, cx: &mut Context<Self>) -> Self {
        Self::open(Source::Flow(flow.id.clone()), root, path, flow.revision, cx)
    }

    /// What a stage did in a repository since it started. `root` is where.
    pub fn of_stage(
        stage: PlanRef,
        repo: String,
        root: PathBuf,
        path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::open(Source::Stage(stage, repo), root, path, 0, cx)
    }

    fn open(source: Source, root: PathBuf, path: String, revision: u64, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            source,
            root,
            path,
            revision,
            content: Content::Reading,
            on_close: Rc::new(|_, _| {}),
            _reading: Task::ready(()),
        };
        this.read(cx);
        this
    }

    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Rc::new(close);
        self
    }

    pub fn is_of(&self, root: &Path, path: &str) -> bool {
        self.root == root && self.path == path
    }

    /// Whether its file is still one of the changes.
    pub fn is_in(&self, flow: &Flow) -> bool {
        let repo = flow.repos.iter().find(|repo| repo.root == self.root && repo.commit.is_none());
        repo.is_some_and(|repo| repo.files.iter().any(|file| file.path == self.path))
    }

    /// Reads it again if the approval is another one. What is shown stays
    /// meanwhile.
    pub fn follow(&mut self, flow: &Flow, cx: &mut Context<Self>) {
        if self.revision != flow.revision {
            self.revision = flow.revision;
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let path = Some(self.path.clone());
        let request = match self.source.clone() {
            Source::Flow(flow) => Request::Diff { flow, root: self.root.clone(), path },
            Source::Stage(of, repo) => {
                Request::StageDiff { plan: of.plan, stage: of.stage.unwrap_or_default(), repo, path }
            }
        };
        let reply = Core::request(request, cx);
        self._reading = cx.spawn(async move |this, cx| {
            let reply = reply.await;
            let parsed = cx
                .background_spawn(async move {
                    reply.map(|reply| match reply {
                        Reply::Text(patch) => (parse(&patch), patch),
                        _ => (None, String::new()),
                    })
                })
                .await;
            // Fails when it was closed.
            let _ = this.update(cx, |this, cx| {
                this.content = match parsed {
                    Ok((Some(files), _)) => Content::Files(cx.new(|cx| DiffState::new(files, cx))),
                    Ok((None, patch)) if patch.trim().is_empty() => {
                        Content::Nothing("There is nothing to compare in this file".into())
                    }
                    Ok((None, patch)) => Content::Text(patch),
                    Err(e) => Content::Nothing(format!("Can not show the changes: {e:#}").into()),
                };
                cx.notify();
            });
        });
    }

    fn render_note(&self, text: impl Into<SharedString>, cx: &App) -> Div {
        h_flex()
            .size_full()
            .p_6()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }
}

impl Render for DiffPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let content = match &self.content {
            Content::Reading => motion::fade_in_late("reading", self.render_note("Reading the changes…", cx))
                .into_any_element(),
            Content::Files(files) => {
                Diff::new(files).header_visible(false).border_0().size_full().into_any_element()
            }
            Content::Text(patch) => div()
                .size_full()
                .overflow_y_scrollbar()
                .p_3()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .child(patch.clone())
                .into_any_element(),
            Content::Nothing(text) => self.render_note(text.clone(), cx).into_any_element(),
        };
        let close = self.on_close.clone();
        v_flex()
            .id("diff-pane")
            .test_support()
            .aria_label(format!("Changes of {}", self.path))
            .size_full()
            .min_w_0()
            .bg(theme.background)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_10()
                    .pl_4()
                    .pr_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(self.path.clone()))
                    .child(
                        Button::new("close-diff")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip("Close the diff")
                            .on_click(move |_, window, cx| close(window, cx)),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}
