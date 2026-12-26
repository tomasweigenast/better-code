//! How the dock draws the tabs: as the kit does, except for a tab that reuses
//! parts of itself.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::ResizeHandleContext;
use gpui_kit::component::dock::{
    BasePanelView, DockArea, DockAreaRenderer, DockContext, DockPlacement, DockSkin, DropIndicator, NodeId,
    PanelState, TabGroupContext, TabGroupRenderer,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plan_panel::PlanPanel;

/// The area of the tabs, and what its settings are changed through.
pub fn dock_area(id: &'static str, window: &mut Window, cx: &mut App) -> (Entity<DockArea>, Rc<DockSkin>) {
    let mut skin = None;
    let area = cx.new(|cx| {
        let kit = skin.insert(DockSkin::new(cx)).clone();
        DockArea::new(id, None, window, cx).with_renderer(Rc::new(Skin(kit)))
    });
    (area, skin.expect("the area was just built"))
}

struct Skin(Rc<DockSkin>);

impl DockAreaRenderer for Skin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.frame(window, cx)
    }

    fn split_frame(&self, node: NodeId, axis: Axis, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.split_frame(node, axis, window, cx)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.center_frame(window, cx)
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.0.render_split_handle(handle, window, cx)
    }

    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        self.0.closed_dock_extent(placement)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.0.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn BasePanelView>> {
        self.0.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(Tabs(self.0.tab_group_renderer()))
    }
}

struct Tabs(Rc<dyn TabGroupRenderer>);

impl TabGroupRenderer for Tabs {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.frame(group, window, cx)
    }

    fn content_frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.0.content_frame(group, window, cx)
    }

    fn render_tab_bar(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> AnyElement {
        self.0.render_tab_bar(group, window, cx)
    }

    /// The kit reuses the last frame of a tab that did not change. When one
    /// changes, gpui draws all of it, and nothing inside can be reused. A plan
    /// changes with every step of a scroll in it, so it is drawn each time and
    /// reuses its own parts instead: the graph and the stage.
    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if group.is_collapsed() || panel.clone().downcast::<PlanPanel>().is_err() {
            return self.0.render_active_panel(panel, group, window, cx);
        }
        // The same place that the kit gives to a tab.
        div()
            .id("tab-content")
            .overflow_y_scroll()
            .overflow_x_hidden()
            .flex_1()
            .child(div().absolute().size_full().child(panel))
            .into_any_element()
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.0.render_drop_indicator(indicator, window, cx)
    }

    fn render_empty(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.0.render_empty(group, window, cx)
    }
}
