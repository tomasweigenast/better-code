//! The sizes that the user leaves behind: the dividers of each kind of panel,
//! and the window. The core keeps them in its UI state, so they survive a
//! restart of the app and of the core. Data that does not parse is ignored:
//! a broken value must never stop the app from starting.

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use bc_proto::{Reply, Request};
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::{
    App, Bounds, Entity, Global, Pixels, Point, Size, Task, Window, WindowBounds, point, px, size,
};
use serde_json::{Value, json};

use crate::core::Core;

/// The dividers, one size per kind of panel, as `{ "review.diff": 640.0 }`.
pub const DIVIDERS: &str = "dividers";
/// The main window, as `{ x, y, width, height, mode }`.
pub const WINDOW: &str = "window";
/// How long a window must stay still before its place is saved.
pub const WINDOW_SAVE_DELAY: Duration = Duration::from_millis(400);

pub const REVIEW_DIFF: &str = "review.diff";
pub const PLAN_DETAIL: &str = "plan.detail";

/// The dividers as they are kept, and the window as it was loaded.
#[derive(Default)]
pub struct Sizes {
    dividers: BTreeMap<String, f32>,
    /// Whether the saved dividers were read; before that nothing is written
    /// over them, and what changed meanwhile is written once they are.
    loaded: bool,
    unsaved: bool,
    /// The window as the user last left it, before any clamping.
    pub window: Option<Saved>,
    /// The window waiting for its save.
    pending_window: Option<Saved>,
    window_save: Option<Task<()>>,
}

impl Global for Sizes {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

/// A window as it is kept: its place and size, and how it was shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saved {
    pub bounds: Bounds<Pixels>,
    pub mode: Mode,
}

/// The dividers that parse: a size is a positive number, anything else is dropped.
pub fn parse_dividers(value: &Value) -> BTreeMap<String, f32> {
    let Some(map) = value.as_object() else { return BTreeMap::new() };
    map.iter()
        .filter_map(|(key, size)| {
            let size = size.as_f64()? as f32;
            (size.is_finite() && size > 0.).then(|| (key.clone(), size))
        })
        .collect()
}

/// The window that parses, or none when any of its numbers does not.
pub fn parse_window(value: &Value) -> Option<Saved> {
    let number = |key: &str| value.get(key)?.as_f64().filter(|n| n.is_finite()).map(|n| n as f32);
    let (x, y) = (number("x")?, number("y")?);
    let (width, height) = (number("width")?, number("height")?);
    if width <= 0. || height <= 0. {
        return None;
    }
    let mode = match value.get("mode")?.as_str()? {
        "windowed" => Mode::Windowed,
        "maximized" => Mode::Maximized,
        "fullscreen" => Mode::Fullscreen,
        _ => return None,
    };
    let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
    Some(Saved { bounds, mode })
}

pub fn window_value(saved: Saved) -> Value {
    let mode = match saved.mode {
        Mode::Windowed => "windowed",
        Mode::Maximized => "maximized",
        Mode::Fullscreen => "fullscreen",
    };
    let Bounds { origin, size } = saved.bounds;
    json!({
        "x": origin.x.as_f32(),
        "y": origin.y.as_f32(),
        "width": size.width.as_f32(),
        "height": size.height.as_f32(),
        "mode": mode,
    })
}

/// `value` held within `low..=high`; when the range is empty, `low` wins.
fn within(value: Pixels, low: Pixels, high: Pixels) -> Pixels {
    value.max(low).min(high.max(low))
}

/// A divider that stays inside its usable limits.
pub fn clamp_divider(size: f32, limits: Range<Pixels>) -> Pixels {
    within(px(size), limits.start, limits.end)
}

/// A window that fits the screen it is shown on: its size is held by the
/// usable area of the screen and its minimum, and its place keeps it inside
/// that area. The saved preference itself is not changed by this.
pub fn fit(saved: Saved, usable: Bounds<Pixels>, min: Size<Pixels>) -> Saved {
    let width = within(saved.bounds.size.width, min.width.min(usable.size.width), usable.size.width);
    let height = within(saved.bounds.size.height, min.height.min(usable.size.height), usable.size.height);
    let x = within(saved.bounds.origin.x, usable.left(), usable.right() - width);
    let y = within(saved.bounds.origin.y, usable.top(), usable.bottom() - height);
    let bounds = Bounds::new(point(x, y), size(width, height));
    Saved { bounds, mode: saved.mode }
}

/// Whether the screen is what holds a window smaller than its saved
/// preference, on either axis. Such a window is not saved: it was small for
/// a moment, and the preference is what the user chose.
pub fn held_by_screen(preference: Bounds<Pixels>, current: Bounds<Pixels>, usable: Bounds<Pixels>) -> bool {
    let short = |pref: Pixels, now: Pixels, screen: Pixels| now < pref && screen < pref;
    short(preference.size.width, current.size.width, usable.size.width)
        || short(preference.size.height, current.size.height, usable.size.height)
}

/// The usable area of the screen with `origin`, or of the main one when the
/// screen is gone.
pub fn usable_area(
    origin: Point<Pixels>,
    displays: &[(Bounds<Pixels>, Bounds<Pixels>)],
) -> Option<Bounds<Pixels>> {
    displays.iter().find(|(full, _)| full.contains(&origin)).or(displays.first()).map(|(_, usable)| *usable)
}

/// The divider of a kind, clamped to its limits. None when nothing was saved.
pub fn divider(key: &str, limits: Range<Pixels>, cx: &App) -> Option<Pixels> {
    let size = cx.try_global::<Sizes>()?.dividers.get(key)?;
    Some(clamp_divider(*size, limits))
}

/// Keeps the size that a divider was left at, for the next one of its kind.
/// Written at once when the dividers are loaded, and kept until then.
pub fn remember_divider(key: &str, size: Pixels, cx: &mut App) {
    let sizes = cx.default_global::<Sizes>();
    let size = size.as_f32();
    if !size.is_finite() || size <= 0. || sizes.dividers.get(key) == Some(&size) {
        return;
    }
    sizes.dividers.insert(key.into(), size);
    sizes.unsaved = true;
    if sizes.loaded {
        save_dividers(cx);
    }
}

fn save_dividers(cx: &mut App) {
    let sizes = cx.default_global::<Sizes>();
    sizes.unsaved = false;
    let value = json!(sizes.dividers);
    Core::request(Request::SetUi { key: DIVIDERS.into(), value }, cx).detach();
}

/// Reads the saved dividers. What was changed before they arrived is kept.
pub fn load_dividers(cx: &mut App) {
    let saved = Core::request(Request::GetUi { key: DIVIDERS.into() }, cx);
    cx.spawn(async move |cx| {
        let Ok(Reply::Value(Some(value))) = saved.await else {
            // Not read: nothing is written over the saved sizes.
            return;
        };
        cx.update(|cx| {
            let sizes = cx.default_global::<Sizes>();
            for (key, size) in parse_dividers(&value) {
                sizes.dividers.entry(key).or_insert(size);
            }
            sizes.loaded = true;
            if sizes.unsaved {
                save_dividers(cx);
            }
        });
    })
    .detach();
}

/// Reads the saved window. Fails softly: the window then opens as a new one.
pub fn load_window(cx: &mut App) -> Task<Option<Saved>> {
    let saved = Core::request(Request::GetUi { key: WINDOW.into() }, cx);
    cx.spawn(async move |cx| {
        let Ok(Reply::Value(Some(value))) = saved.await else { return None };
        let window = parse_window(&value);
        cx.update(|cx| cx.default_global::<Sizes>().window = window);
        window
    })
}

/// Remembers the place of the main window, once it stays still. A window held
/// smaller by the screen does not replace the preference.
pub fn window_changed(window: &Window, cx: &mut App) {
    let saved = current(window);
    let usable = usable_of(window, cx);
    let sizes = cx.default_global::<Sizes>();
    if let Some(preference) = sizes.window
        && held_by_screen(preference.bounds, saved.bounds, usable)
    {
        return;
    }
    sizes.pending_window = Some(saved);
    let save = cx.spawn(async move |cx| {
        cx.background_executor().timer(WINDOW_SAVE_DELAY).await;
        let _ = cx.update(|cx| {
            if let Some(saved) = flush_window(cx) {
                saved.detach();
            }
        });
    });
    cx.default_global::<Sizes>().window_save = Some(save);
}

/// Sends the window that was changed and not saved yet, if any.
pub fn flush_window(cx: &mut App) -> Option<Task<anyhow::Result<Reply>>> {
    let sizes = cx.default_global::<Sizes>();
    sizes.window_save = None;
    let saved = sizes.pending_window.take()?;
    sizes.window = Some(saved);
    Some(Core::request(Request::SetUi { key: WINDOW.into(), value: window_value(saved) }, cx))
}

/// The place and the size of a window as they are kept.
pub fn current(window: &Window) -> Saved {
    let (bounds, mode) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (bounds, Mode::Windowed),
        WindowBounds::Maximized(bounds) => (bounds, Mode::Maximized),
        WindowBounds::Fullscreen(bounds) => (bounds, Mode::Fullscreen),
    };
    Saved { bounds, mode }
}

/// The usable area of the screen the window is on.
pub fn usable_of(window: &Window, cx: &App) -> Bounds<Pixels> {
    window
        .display(cx)
        .or_else(|| cx.primary_display())
        .map(|display| display.visible_bounds())
        .unwrap_or_else(|| Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1080.))))
}

/// Keeps the size of the first panel of a divider when the user lets go of it.
pub fn resized(state: &Entity<ResizableState>, key: &'static str, cx: &mut App) {
    if let Some(size) = state.read(cx).sizes().first().copied() {
        remember_divider(key, size, cx);
    }
}

/// The smallest a window may be, so that the app can still be used.
pub const WINDOW_MIN: Size<Pixels> = Size { width: px(640.), height: px(400.) };
/// The size of a window that was never saved.
pub const WINDOW_DEFAULT: Size<Pixels> = Size { width: px(1240.), height: px(800.) };

/// Where the main window opens: as it was left, fitted to the screens that
/// there are now, or centred when nothing was saved.
pub fn main_window_bounds(saved: Option<Saved>, cx: &App) -> WindowBounds {
    let displays: Vec<_> = cx.displays().iter().map(|d| (d.bounds(), d.visible_bounds())).collect();
    let Some(saved) = saved else {
        return WindowBounds::Windowed(Bounds::centered(None, WINDOW_DEFAULT, cx));
    };
    let usable = usable_area(saved.bounds.origin, &displays)
        .unwrap_or(Bounds::new(point(px(0.), px(0.)), WINDOW_DEFAULT));
    let fitted = fit(saved, usable, WINDOW_MIN).bounds;
    match saved.mode {
        Mode::Windowed => WindowBounds::Windowed(fitted),
        Mode::Maximized => WindowBounds::Maximized(fitted),
        Mode::Fullscreen => WindowBounds::Fullscreen(fitted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn dividers_that_are_broken_are_dropped() {
        let value: Value = serde_json::from_str(
            r#"{ "review.diff": 640.5, "plan.detail": "wide", "bad": -3, "zero": 0, "n": null }"#,
        )
        .unwrap();
        let parsed = parse_dividers(&value);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed["review.diff"], 640.5);
        assert!(parse_dividers(&Value::from(42)).is_empty());
        assert!(parse_dividers(&Value::Null).is_empty());
    }

    #[test]
    fn a_divider_is_clamped_to_its_limits() {
        let limits = px(384.)..Pixels::MAX;
        assert_eq!(clamp_divider(100., limits.clone()), px(384.));
        assert_eq!(clamp_divider(900., limits), px(900.));
    }

    #[test]
    fn the_window_round_trips_through_its_value() {
        let saved = Saved { bounds: rect(10., 20., 1240., 800.), mode: Mode::Maximized };
        assert_eq!(parse_window(&window_value(saved)), Some(saved));
    }

    #[test]
    fn a_broken_window_is_not_parsed() {
        let window = |text: &str| parse_window(&serde_json::from_str::<Value>(text).unwrap());
        assert_eq!(window(r#"{ "x": 1, "y": 2, "width": 0, "height": 5, "mode": "windowed" }"#), None);
        assert_eq!(window(r#"{ "x": 1, "y": 2, "width": 5, "height": 5, "mode": "tiny" }"#), None);
        assert_eq!(window(r#"{ "x": 1, "width": 5, "height": 5, "mode": "windowed" }"#), None);
        assert_eq!(window(r#""garbage""#), None);
    }

    #[test]
    fn a_window_bigger_than_the_screen_is_fitted_and_moved_inside() {
        let usable = rect(0., 25., 1440., 875.);
        let min = WINDOW_MIN;
        let saved = Saved { bounds: rect(1200., 900., 2000., 1000.), mode: Mode::Windowed };
        let fitted = fit(saved, usable, min).bounds;
        assert_eq!(fitted, rect(0., 25., 1440., 875.));
        // The preference itself is untouched: fit returns a new value.
        assert_eq!(saved.bounds.size.width, px(2000.));
    }

    #[test]
    fn a_window_smaller_than_the_minimum_gets_the_minimum() {
        let usable = rect(0., 0., 1440., 900.);
        let saved = Saved { bounds: rect(100., 100., 100., 100.), mode: Mode::Windowed };
        assert_eq!(fit(saved, usable, WINDOW_MIN).bounds.size, WINDOW_MIN);
    }

    #[test]
    fn a_window_off_the_screen_comes_back_on_it() {
        let usable = rect(0., 0., 1440., 900.);
        let saved = Saved { bounds: rect(-500., 5000., 800., 600.), mode: Mode::Windowed };
        assert_eq!(fit(saved, usable, WINDOW_MIN).bounds, rect(0., 300., 800., 600.));
    }

    #[test]
    fn a_small_window_held_by_a_small_screen_keeps_the_preference() {
        let preference = rect(0., 0., 1440., 900.);
        let usable = rect(0., 0., 1024., 700.);
        // Held by the screen: smaller than the preference where the screen is too.
        assert!(held_by_screen(preference, rect(0., 0., 1024., 700.), usable));
        // The user made it smaller on a screen that could show it all: a change.
        assert!(!held_by_screen(preference, rect(0., 0., 1000., 600.), rect(0., 0., 1920., 1080.)));
        // Bigger than the preference: a change.
        assert!(!held_by_screen(preference, rect(0., 0., 1440., 900.), usable));
    }

    #[test]
    fn the_usable_area_is_the_one_of_the_screen_the_window_is_on_or_the_first() {
        let first = (rect(0., 0., 1440., 900.), rect(0., 25., 1440., 875.));
        let second = (rect(1440., 0., 1920., 1080.), rect(1440., 0., 1920., 1055.));
        let displays = [first, second];
        assert_eq!(usable_area(point(px(1500.), px(10.)), &displays), Some(second.1));
        // A screen that is gone: the first one.
        assert_eq!(usable_area(point(px(9000.), px(10.)), &displays), Some(first.1));
        assert_eq!(usable_area(point(px(0.), px(0.)), &[]), None);
    }
}
