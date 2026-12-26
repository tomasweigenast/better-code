//! The sizes that stay: the window and the dividers, as the core keeps them.

use std::sync::Arc;

use gpui_kit::{TestAppContext, px, size};
use serde_json::{Value, json};

use super::*;
use crate::sizes::{self, REVIEW_DIFF};

/// What the fake core keeps for these tests.
pub const KEYS: [&str; 3] = [sizes::DIVIDERS, sizes::WINDOW, sizes::REVIEW_WINDOW];

fn stored(link: &Fake, key: &str) -> Option<Value> {
    link.sizes.lock().get(key).cloned()
}

#[gpui_kit::test]
async fn a_window_size_is_kept_once_it_stops_moving(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    let mut ui = Ui::new(cx, link.clone()).await;
    ui.snapshot(vec![]);
    ui.cx.simulate_window_resize(ui.window, size(px(1100.), px(640.)));
    ui.settle();
    assert!(stored(&link, "window").is_none(), "not saved while it is still changing");
    ui.wait(1000);
    let saved = stored(&link, "window").expect("the window is saved");
    assert_eq!(saved["width"].as_f64(), Some(1100.));
    assert_eq!(saved["height"].as_f64(), Some(640.));
    assert_eq!(saved["mode"], "windowed");
}

#[gpui_kit::test]
async fn a_divider_size_is_kept_for_the_next_one_of_its_kind(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    link.sizes.lock().insert("dividers".into(), json!({ REVIEW_DIFF: 500.0 }));
    let mut ui = Ui::new(cx, link.clone()).await;
    ui.snapshot(vec![]);
    let limits = px(384.)..px(10_000.);
    assert_eq!(ui.cx.update(|cx| sizes::divider(REVIEW_DIFF, limits.clone(), cx)), Some(px(500.)));
    ui.cx.update(|cx| sizes::remember_divider(REVIEW_DIFF, px(700.), cx));
    ui.settle();
    let saved = stored(&link, "dividers").expect("the divider is saved");
    assert_eq!(saved[REVIEW_DIFF].as_f64(), Some(700.));
}

#[gpui_kit::test]
async fn a_saved_divider_is_clamped_to_its_limits(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    link.sizes.lock().insert("dividers".into(), json!({ REVIEW_DIFF: 10.0 }));
    let mut ui = Ui::new(cx, link.clone()).await;
    ui.snapshot(vec![]);
    let limits = px(384.)..px(10_000.);
    assert_eq!(ui.cx.update(|cx| sizes::divider(REVIEW_DIFF, limits, cx)), Some(px(384.)));
}

#[gpui_kit::test]
async fn broken_saved_sizes_do_not_stop_the_app(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    link.sizes.lock().insert("dividers".into(), json!({ REVIEW_DIFF: "wide" }));
    link.sizes.lock().insert("window".into(), json!({ "x": "left", "width": 5 }));
    let mut ui = Ui::new(cx, link.clone()).await;
    ui.snapshot(vec![]);
    let limits = px(384.)..px(10_000.);
    assert_eq!(ui.cx.update(|cx| sizes::divider(REVIEW_DIFF, limits, cx)), None);
    // The app still works: a change is still kept.
    ui.cx.simulate_window_resize(ui.window, size(px(1000.), px(600.)));
    ui.wait(1000);
    assert_eq!(stored(&link, "window").expect("saved")["width"].as_f64(), Some(1000.));
}

#[gpui_kit::test]
async fn the_first_divider_that_is_moved_is_kept(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    let mut ui = Ui::new(cx, link.clone()).await;
    ui.snapshot(vec![]);
    assert!(stored(&link, "dividers").is_none(), "nothing was ever saved");
    ui.cx.update(|cx| sizes::remember_divider(REVIEW_DIFF, px(700.), cx));
    ui.settle();
    assert_eq!(stored(&link, "dividers"), Some(json!({ REVIEW_DIFF: 700.0 })));
}

#[gpui_kit::test]
async fn the_place_of_the_review_window_is_read_when_the_app_starts(cx: &mut TestAppContext) {
    let link = Arc::new(Fake::default());
    let place = json!({ "x": 10.0, "y": 20.0, "width": 900.0, "height": 700.0, "mode": "windowed" });
    link.sizes.lock().insert("review-window".into(), place.clone());
    let mut ui = Ui::new(cx, link).await;
    ui.snapshot(vec![]);
    let kept = ui.cx.update(|cx| sizes::preference(sizes::REVIEW_WINDOW, cx));
    assert_eq!(kept, sizes::parse_window(&place));
    assert!(kept.is_some());
}
