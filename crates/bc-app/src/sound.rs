//! The sound that says something waits for the user. It always plays: there
//! is no setting for it, because the user wants to hear it even when the
//! window is in front.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

/// Short and discreet.
const SOUND: &str = "/System/Library/Sounds/Tink.aiff";

/// Whether a sound is playing now. A second one while it plays is dropped:
/// a batch of waits is one sound, and they must not stack up.
static PLAYING: AtomicBool = AtomicBool::new(false);

/// How the sound is played. The app puts [`system`]; tests and the demo put
/// their own, so that they count the sounds or stay silent.
#[derive(Clone)]
pub struct Alert(pub Arc<dyn Fn(&App) + Send + Sync>);

impl gpui_kit::Global for Alert {}

/// Plays the alert of the app, if there is one.
pub fn ring(cx: &App) {
    if let Some(alert) = cx.try_global::<Alert>().map(|alert| alert.0.clone()) {
        alert(cx);
    }
}

/// Plays the system sound on a background task, without waiting for it.
pub fn system(cx: &App) {
    if PLAYING.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.background_spawn(async {
        // A failure is silent: the sound is a courtesy, not the notice.
        let _ = afplay();
        PLAYING.store(false, Ordering::SeqCst);
    })
    .detach();
}

/// Runs `afplay` and waits for it, so that the child is reaped.
fn afplay() -> std::io::Result<()> {
    let mut child = Command::new("/usr/bin/afplay")
        .arg(SOUND)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child.wait()?;
    Ok(())
}

/// For the demo, which makes no noise unless it is asked to.
#[cfg(feature = "driver")]
pub fn silent() -> Alert {
    Alert(Arc::new(|_| {}))
}
