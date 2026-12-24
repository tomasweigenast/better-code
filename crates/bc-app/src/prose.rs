//! Markdown that agents wrote.

use gpui_kit::component::text::TextView;
use gpui_kit::*;

/// Images stay out: to load one is to tell its server whatever the agent put
/// in the address.
pub fn prose(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    TextView::markdown(id, text)
        .image_source(|_| ImageSource::from(|_: &mut Window, _: &mut App| None))
        .selectable(true)
}
