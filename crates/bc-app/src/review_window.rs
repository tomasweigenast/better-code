//! The review in a window of its own, when the setting `review-window` is on.
//! The review itself is the same panel as the tab: only where it is shown
//! differs. Its window is maximized the first time, and then keeps the place
//! and size the user left, like the main window.

use std::collections::{HashMap, HashSet};

use bc_proto::FlowId;
use gpui_kit::component::input::Escape;
use gpui_kit::component::{ActiveTheme, TitleBar, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::menus::{ClosePanel, CloseWindow};
use crate::review_panel::{self, ReviewPanel};
use crate::sizes;

/// The review windows that are open, by the work they show, and their ids.
#[derive(Default)]
struct Open {
    by_flow: HashMap<FlowId, AnyWindowHandle>,
    ids: HashSet<WindowId>,
}

impl Global for Open {}

/// Whether Review opens in a window of its own.
pub fn wanted(cx: &App) -> bool {
    Core::global(cx).read(cx).snapshot.settings.review_window
}

/// Opens the review of `flow` in a window of its own, or brings the window
/// that shows it to the front: one window per review.
pub fn open(flow: FlowId, cx: &mut App) {
    if let Some(handle) = window_of(&flow, cx) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let screen = cx.active_window().and_then(|handle| {
        handle
            .update(cx, |_, window, cx| window.display(cx).map(|display| display.visible_bounds()))
            .ok()
            .flatten()
    });
    let bounds = sizes::maximized_bounds(sizes::preference(sizes::REVIEW_WINDOW, cx), screen, cx);
    // The headless platform of the tests cannot zoom a window, which is how a
    // maximized one opens: there it opens at the same place and size, not zoomed.
    #[cfg(test)]
    let bounds = match bounds {
        WindowBounds::Maximized(bounds) => WindowBounds::Windowed(bounds),
        other => other,
    };
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(sizes::WINDOW_MIN),
        ..TitleBar::window_options()
    };
    let shown = flow.clone();
    // Registered as the window is built, so that a second click finds it at once.
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        let handle = window.window_handle();
        let open = cx.default_global::<Open>();
        open.by_flow.insert(flow, handle);
        open.ids.insert(handle.window_id());
        cx.new(|cx| ReviewWindow::new(shown, window, cx))
    });
    opened.detach_and_log_err(cx);
}

/// The window that shows the review of `flow`, if one is open.
pub fn window_of(flow: &FlowId, cx: &App) -> Option<AnyWindowHandle> {
    let handle = *cx.try_global::<Open>()?.by_flow.get(flow)?;
    // A window that was closed is no longer updated.
    cx.windows().iter().any(|open| open.window_id() == handle.window_id()).then_some(handle)
}

/// Forgets the review window that was closed. Returns whether it was one.
pub fn closed(id: WindowId, cx: &mut App) -> bool {
    let open = cx.default_global::<Open>();
    open.by_flow.retain(|_, handle| handle.window_id() != id);
    open.ids.remove(&id)
}

/// Closes every review window, when the main window goes.
pub fn close_all(cx: &mut App) {
    let handles: Vec<_> = cx.default_global::<Open>().by_flow.values().copied().collect();
    for handle in handles {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// The window of one review: the panel, with what it needs to close.
pub struct ReviewWindow {
    flow: FlowId,
    core: Entity<Core>,
    panel: Entity<ReviewPanel>,
    /// Where the keys of the window go when nothing in it has the focus.
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ReviewWindow {
    fn new(flow: FlowId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let panel = cx.new(|cx| ReviewPanel::new(flow.clone(), window, cx));
        let subscriptions = vec![
            cx.observe_in(&core, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_window_bounds(window, |_, window, cx| {
                sizes::window_changed(sizes::REVIEW_WINDOW, window, cx)
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { flow, core, panel, focus, _subscriptions: subscriptions }
    }

    /// Closes the window when the work no longer waits for a review, as the
    /// tab does: after an approval, a send back, or a change of the work.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waits = self.core.read(cx).snapshot.flow(&self.flow).is_some_and(review_panel::shows);
        if waits {
            cx.notify();
        } else {
            window.remove_window();
        }
    }
}

impl Render for ReviewWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = {
            let snapshot = &self.core.read(cx).snapshot;
            match self.core.read(cx).snapshot.flow(&self.flow) {
                Some(flow) => format!("Review: {}", review_panel::title(snapshot, flow)),
                None => "Review".into(),
            }
        };
        window.set_window_title(&title);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Before the panel, which may keep the Escape for what it shows.
            .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                if this.panel.read(cx).wants_escape() {
                    return;
                }
                cx.stop_propagation();
                window.remove_window();
            }))
            // The window's own commands: the tab's ones would act on the main window.
            .on_action(cx.listener(|_, _: &ClosePanel, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .child(TitleBar::new().child(div().min_w_0().truncate().text_sm().child(title)))
            .child(div().flex_1().min_h_0().child(self.panel.clone()))
    }
}
