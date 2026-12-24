//! The notice of a newer release: asked at most once, shown quietly, and
//! dismissed for that version. The network is a fake here.

use std::sync::atomic::{AtomicUsize, Ordering};

use bc_proto::Settings;

use super::*;
use crate::updates::{Fetcher, RELEASES_FOR_TESTS};

/// Newer than any version of the app, so the tests still pass after a release.
const NEWER: &str = "v999.0.0";

/// A fetcher that counts its calls and answers with `body`.
fn fetcher(body: Result<String, &'static str>) -> (Fetcher, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let fetch = move || {
        counted.fetch_add(1, Ordering::SeqCst);
        body.clone().map_err(anyhow::Error::msg)
    };
    (Fetcher(Arc::new(fetch)), calls)
}

fn release(tag: &str) -> String {
    format!(r#"{{"tag_name":"{tag}","html_url":"{RELEASES_FOR_TESTS}tag/{tag}","draft":false}}"#)
}

#[gpui_kit::test]
async fn a_newer_release_is_offered_once_and_can_be_dismissed(cx: &mut TestAppContext) {
    let (fetch, calls) = fetcher(Ok(release(NEWER)));
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.cx.update(|cx| cx.set_global(fetch));
    ui.snapshot(vec![]);
    assert!(ui.sees("update-open"));
    assert!(ui.sees("update-dismiss"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    ui.click("update-dismiss");
    assert!(!ui.sees("update-open"));
    // Still hidden after another snapshot, and not asked again in this run.
    ui.snapshot(vec![]);
    assert!(!ui.sees("update-open"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let saved = ui.link.release_check.lock().clone().unwrap();
    assert_eq!(saved["dismissed"], "999.0.0");
}

#[gpui_kit::test]
async fn an_older_public_release_is_no_news(cx: &mut TestAppContext) {
    let (fetch, _) = fetcher(Ok(release("v0.25.1")));
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.cx.update(|cx| cx.set_global(fetch));
    ui.snapshot(vec![]);
    assert!(!ui.sees("update-open"));
}

#[gpui_kit::test]
async fn nothing_is_asked_when_the_user_turned_it_off(cx: &mut TestAppContext) {
    let (fetch, calls) = fetcher(Ok(release(NEWER)));
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.cx.update(|cx| cx.set_global(fetch));
    let settings = Settings { check_updates: false, ..Settings::default() };
    ui.link.update(Update::Snapshot(Snapshot { settings, ..Snapshot::default() }));
    ui.settle();
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!ui.sees("update-open"));
}

#[gpui_kit::test]
async fn a_failed_check_says_nothing(cx: &mut TestAppContext) {
    let (fetch, calls) = fetcher(Err("offline"));
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.cx.update(|cx| cx.set_global(fetch));
    ui.snapshot(vec![]);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!ui.sees("update-open"));
    assert!(ui.link.release_check.lock().is_some(), "the check is still recorded");
}

#[gpui_kit::test]
async fn a_release_that_is_not_ours_to_link_is_not_shown(cx: &mut TestAppContext) {
    let body = format!(r#"{{"tag_name":"{NEWER}","html_url":"https://evil.example/x","draft":false}}"#);
    let (fetch, _) = fetcher(Ok(body));
    let mut ui = Ui::new(cx, Arc::default()).await;
    ui.cx.update(|cx| cx.set_global(fetch));
    ui.snapshot(vec![]);
    assert!(!ui.sees("update-open"));
}

#[test]
fn versions_and_links_are_checked_before_they_are_used() {
    use crate::updates::{Version, newer, parse_release};
    assert!(newer(&Version::parse("1.0.0").unwrap(), "1.0.0-rc.1"));
    assert!(parse_release(&release("v1.0.0")).is_some());
    assert!(parse_release(&release("latest")).is_none());
}
