//! The layout of the window, which the core keeps between runs.

use std::time::Duration;

use bc_proto::{Reply, Request};
use gpui_kit::component::dock::DockAreaState;
use gpui_kit::*;
use serde_json::{Value, json};

use super::{Restore, SIDEBAR_RANGE, Workspace};
use crate::core::Core;
use crate::model::{self, Subject};
use crate::review_panel;
use crate::sizes;

const LAYOUT: &str = "layout";
const SAVE_DELAY: Duration = Duration::from_millis(400);

impl Workspace {
    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = Restore::Loading;
        sizes::load_dividers(cx);
        // For the next review that opens in a window of its own.
        sizes::load_window(sizes::REVIEW_WINDOW, cx).detach();
        let saved = Core::request(Request::GetUi { key: LAYOUT.into() }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match saved {
                    Ok(Reply::Value(Some(value))) => this.load_layout(value, window, cx),
                    Ok(_) => {}
                    // Not done, or the next change would replace what is saved.
                    Err(_) => return this.restore = Restore::Pending,
                }
                this.restore = Restore::Done;
                this.core_changed(window, cx);
            });
        })
        .detach();
    }

    fn load_layout(&mut self, saved: Value, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(width) = saved["sidebar"]["width"].as_f64() {
            self.sidebar_width = px(width as f32).clamp(SIDEBAR_RANGE.start, SIDEBAR_RANGE.end);
        }
        self.sidebar_open = saved["sidebar"]["open"].as_bool().unwrap_or(true);
        // A layout of another version is not worth an error.
        let Ok(mut state) = serde_json::from_value::<DockAreaState>(saved["dock"].clone()) else { return };
        let snapshot = &self.core.read(cx).snapshot;
        state.center = model::prune_layout(state.center, &|subject| match subject {
            Subject::Session(id) => snapshot.session(id).is_some(),
            Subject::Agent(id) => snapshot.agent(id).is_some(),
            Subject::Tasks(id) => snapshot.project(id).is_some(),
            Subject::Plan(id) => snapshot.plan(id).is_some(),
            Subject::Review(id) => snapshot.flow(id).is_some_and(review_panel::shows),
        });
        // Tabs opened while it was being read win.
        if self.panels(cx).is_empty() {
            let loaded = self.area.update(cx, |area, cx| area.load(state, window, cx));
            if loaded.is_ok()
                && let Some(panel) = self.current(cx)
            {
                self.select(panel, window, cx);
            }
        }
    }

    pub(super) fn layout_request(&self, cx: &App) -> Request {
        let dock = self.area.read(cx).dump(cx);
        let sidebar = json!({ "width": self.sidebar_width.as_f32(), "open": self.sidebar_open });
        Request::SetUi { key: LAYOUT.into(), value: json!({ "dock": dock, "sidebar": sidebar }) }
    }

    pub(super) fn save_later(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.restore, Restore::Done) {
            return;
        }
        self.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let saved = this.update(cx, |this, cx| Core::request(this.layout_request(cx), cx));
            if let Ok(saved) = saved {
                // Without a core there is nowhere to save it; the next change tries again.
                let _ = saved.await;
            }
            let _ = this.update(cx, |this, _| this.save = None);
        }));
    }
}
