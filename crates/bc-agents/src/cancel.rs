use std::sync::Arc;
use std::sync::mpsc::SyncSender;

use parking_lot::Mutex;

use crate::process::Signal;

/// Ends runs from another thread. Clones are the same one, and it can be
/// shared by several runs.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    cancelled: bool,
    /// Processes that wait for something to happen.
    waiting: Vec<(u32, SyncSender<Signal>)>,
}

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns at once: [`run`](crate::run) ends when the processes are gone.
    pub fn cancel(&self) {
        let mut state = self.0.lock();
        state.cancelled = true;
        for (_, process) in &state.waiting {
            // If it is full, the run is busy and will notice by itself.
            let _ = process.try_send(Signal::Wake);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.lock().cancelled
    }

    pub(crate) fn wakes(&self, pid: u32, process: SyncSender<Signal>) {
        self.0.lock().waiting.push((pid, process));
    }

    pub(crate) fn forget(&self, pid: u32) {
        self.0.lock().waiting.retain(|(waiting, _)| *waiting != pid);
    }
}
