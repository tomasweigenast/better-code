//! The sizes that stay: the window and the dividers, as the core keeps them.

use std::sync::Arc;

use gpui_kit::{TestAppContext, px, size};
use serde_json::{Value, json};

use super::*;
use crate::sizes::{self, REVIEW_DIFF};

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
