//! Keeps the Mac from sleeping while something works and it is plugged in,
//! with `caffeinate`. Only the setting `keep_awake` asks for it.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use crate::{Core, log};

/// Before it is started again after it failed or ended by itself. Not a tight loop.
const RETRY: Duration = Duration::from_secs(60);

/// While it runs, how often it is looked at to see whether it is still there.
const LOOK: Duration = Duration::from_secs(30);

/// Starts the thread that keeps the Mac awake as the settings and the work say.
/// It holds the core only weakly, and it ends when the core closes.
pub(crate) fn spawn(core: &Arc<Core>) {
    let Some(command) = core.config.caffeinate.clone() else { return };
    let weak = Arc::downgrade(core);
    let spawned = thread::Builder::new().name("awake".into()).spawn(move || keep(weak, &command));
    if let Err(e) = spawned {
        log!("the Mac is not kept awake: {e}");
    }
}

fn keep(core: Weak<Core>, command: &Path) {
    let mut keeper: Option<Child> = None;
    // Not before this, after a failure or an end by itself.
    let mut retry_at: Option<Instant> = None;
    let mut reported = false;
    loop {
        if let Some(child) = keeper.as_mut()
            && !matches!(child.try_wait(), Ok(None))
        {
            keeper = None;
            retry_at = Some(Instant::now() + RETRY);
            log!("caffeinate ended by itself; the Mac is kept awake again later");
        }
        let Some(core) = core.upgrade() else {
            // The core is gone without closing: the process ends with it.
            if let Some(mut child) = keeper.take() {
                end(&mut child);
            }
            return;
        };
        let mut state = core.state();
        if state.stopping() {
            drop(state);
            if let Some(mut child) = keeper.take() {
                end(&mut child);
            }
            return;
        }
        let want = state.snapshot.settings.keep_awake && state.has_work();
        if !want {
            retry_at = None;
        }
        let retry_due = retry_at.is_none_or(|at| Instant::now() >= at);
        // Nothing to do: wait for a change, or for the time that matters.
        if want == keeper.is_some() || (want && !retry_due) {
            let timeout = if keeper.is_some() {
                Some(LOOK)
            } else {
                retry_at.map(|at| at.saturating_duration_since(Instant::now()))
            };
            match timeout {
                Some(timeout) => drop(core.changed.wait_for(&mut state, timeout)),
                None => core.changed.wait(&mut state),
            }
            continue;
        }
        // Not under the lock: starting and ending a process take time.
        drop(state);
        if want {
            match start(command) {
                Ok(child) => {
                    keeper = Some(child);
                    retry_at = None;
                }
                Err(e) => {
                    retry_at = Some(Instant::now() + RETRY);
                    if !reported {
                        reported = true;
                        log!("can't keep the Mac awake with {}: {e}", command.display());
                    }
                }
            }
        } else if let Some(mut child) = keeper.take() {
            end(&mut child);
        }
    }
}

/// `-w` ends it if the core dies in any way, and `-s` keeps the Mac awake only
/// while it is plugged in.
fn start(command: &Path) -> std::io::Result<Child> {
    Command::new(command)
        .args(["-s", "-w", &std::process::id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Ends it and takes its exit, so that it does not stay as a zombie.
fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}
