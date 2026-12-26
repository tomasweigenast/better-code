//! Markdown that agents wrote.

use gpui_kit::component::text::{MarkdownExtensions, MarkdownNode, TextView, TextViewState};
use gpui_kit::*;

/// Images stay out: to load one is to tell its server whatever the agent put
/// in the address.
pub fn prose(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    safe(TextView::markdown(id, text))
}

fn safe(view: TextView) -> TextView {
    view.image_source(|_| ImageSource::from(|_: &mut Window, _: &mut App| None)).selectable(true)
}

/// Where the head of a page goes in its source: the only block that the app
/// draws by itself, and only as the first one.
const HEAD: &str = "```bc-head\n```";

/// A long text below something of the app, its head, that scrolls with it.
///
/// Both are one list that lays out only what is in view, so the head is a
/// block of the text. It has no text of its own: selecting and copying skip it.
pub struct Page {
    state: Entity<TextViewState>,
    extensions: MarkdownExtensions,
    text: SharedString,
}

impl Page {
    /// `head` is called while the page is laid out: it may read any view, and
    /// what it reads keeps it up to date.
    pub fn new<E: IntoElement>(
        head: impl Fn(&mut Window, &mut App) -> E + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let extensions = MarkdownExtensions::default()
            .block_parser(|node, source| {
                let first = source.offset() == 0 && node.position()?.start.offset == 0;
                (first && source.node_source(node) == Some(HEAD))
                    .then(|| MarkdownNode::new("head", ()).text("").markdown(""))
            })
            .block_renderer("head", move |_, window, cx| head(window, cx));
        Self { state: cx.new(|cx| TextViewState::markdown(HEAD, cx)), extensions, text: "".into() }
    }

    /// The page with `text`. It takes the whole size of its parent.
    pub fn show(&mut self, text: &str, cx: &mut Context<Self>) -> TextView {
        if self.text != text {
            self.text = text.to_owned().into();
            let source = format!("{HEAD}\n\n{text}");
            let state = self.state.clone();
            // A long text is read in the background, and what was there stays
            // until it is ready. After the first frame, that is the head.
            cx.defer(move |cx| state.update(cx, |state, cx| state.set_text(&source, cx)));
        }
        safe(TextView::new(&self.state)).scrollable(true).markdown_extensions(self.extensions.clone())
    }
}
