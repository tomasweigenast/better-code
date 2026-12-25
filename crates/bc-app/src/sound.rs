//! The sound that says something waits for the user. It plays also when the
//! window is in front, because the user wants to hear it then too. The setting
//! `sound` turns it off.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::*;

/// Two short notes, like a drop. Inside the binary, so that it is there also
/// without the bundle of the app.
const SOUND: &[u8] = include_bytes!("../assets/drop.wav");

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

/// Plays the sound on a background task, without waiting for it.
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

/// Runs `afplay` and waits for it, so that the child is reaped. It only plays
/// files, so the sound is in one of this user while it plays.
fn afplay() -> std::io::Result<()> {
    let mut file = tempfile::Builder::new().prefix("better-code-").suffix(".wav").tempfile()?;
    file.write_all(SOUND)?;
    file.flush()?;
    let mut child = Command::new("/usr/bin/afplay")
        .arg(file.path())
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

#[cfg(test)]
mod tests {
    use super::SOUND;

    /// 16 bits, mono, 44100 Hz, 0.4 seconds.
    #[test]
    fn the_sound_is_the_whole_wav() {
        let number = |at: usize| u32::from_le_bytes(SOUND[at..at + 4].try_into().unwrap());
        assert_eq!((&SOUND[..4], &SOUND[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
        assert_eq!((SOUND[22], number(24), SOUND[34]), (1, 44_100, 16));
        assert_eq!(number(40) as usize, 17_640 * 2);
        assert_eq!(SOUND.len(), 44 + 17_640 * 2);
    }
}
