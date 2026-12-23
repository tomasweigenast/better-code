//! Shows a session in the user's terminal.

mod detach;
mod filter;
mod screen;

use std::fs::File;
use std::io::{self, ErrorKind, IsTerminal, Read, Write};
use std::os::fd::AsRawFd;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use bc_client::Client;
use bc_proto::{Frame, UnixStream};
use parking_lot::Mutex;
use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGWINCH};
use signal_hook::iterator::Signals;

use crate::output::terminal_size;
use detach::Detach;

/// Why it stopped showing the session.
enum End {
    Detached,
    Exited(u32),
    Lost(String),
    Signal(i32),
}

/// How long the rest of a key's sequence can take. It normally comes in the
/// same read; what is typed is not held back longer than this.
const KEY_REST: Duration = Duration::from_millis(50);

/// Shows the session until it ends, the connection is lost, or the user
/// detaches. The exit code is the one of the session.
pub fn attach(session: &str) -> Result<ExitCode> {
    ensure!(io::stdin().is_terminal() && io::stdout().is_terminal(), "attaching needs a terminal");
    // Before anything changes, so that no signal finds the terminal changed
    // and nobody to restore it.
    let signals = Signals::new([SIGWINCH, SIGTERM, SIGHUP, SIGINT, SIGQUIT])?;
    let size = terminal_size().unwrap_or_default();
    let stream = Client::connect_or_start()?.attach(session, size)?;
    let writer = Arc::new(Mutex::new(stream.try_clone()?));

    let (tx, end) = channel();
    let restore = screen::enter(size)?;
    spawn("attach-signals", &tx, {
        let writer = writer.clone();
        move || watch_signals(signals, &writer)
    })?;
    spawn("attach-input", &tx, move || read_keys(&writer))?;
    spawn("attach-output", &tx, move || show(stream))?;
    let end = end.recv()?;
    screen::restore(matches!(end, End::Exited(_)));
    drop(restore);

    // Without a terminal there is nobody to tell.
    let say = |text: String| drop(writeln!(io::stderr(), "[{text}]"));
    match end {
        End::Detached => {
            say(format!("detached; `bcode attach {session}` comes back"));
            Ok(ExitCode::SUCCESS)
        }
        End::Exited(code) => {
            say(format!("session {session} ended"));
            // A code that does not fit must not look like a success.
            Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
        }
        End::Signal(signal) => Ok(ExitCode::from(128 + signal as u8)),
        End::Lost(reason) => bail!("lost the connection to the core: {reason}"),
    }
}

fn spawn(name: &str, end: &Sender<End>, work: impl FnOnce() -> End + Send + 'static) -> io::Result<()> {
    let end = end.clone();
    thread::Builder::new().name(name.into()).spawn(move || end.send(work()))?;
    Ok(())
}

fn watch_signals(mut signals: Signals, core: &Mutex<UnixStream>) -> End {
    for signal in signals.forever() {
        if signal != SIGWINCH {
            return End::Signal(signal);
        }
        if let Some(size) = terminal_size() {
            // If this fails the reader of the output finds out too.
            let _ = Frame::Size(size).write(&mut *core.lock());
        }
    }
    unreachable!("the signals are never closed")
}

fn read_keys(core: &Mutex<UnixStream>) -> End {
    let result = (|| -> io::Result<()> {
        // Unbuffered: waiting for input looks at the descriptor.
        let mut stdin = File::from(std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned()?);
        let mut detach = Detach::default();
        let mut buf = [0; 16 << 10];
        loop {
            let (keys, detached) = if detach.pending() && !readable(&stdin, KEY_REST) {
                (detach.flush(), false)
            } else {
                match stdin.read(&mut buf) {
                    // The terminal is gone.
                    Ok(0) => return Ok(()),
                    Ok(n) => detach.feed(&buf[..n]),
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            };
            if !keys.is_empty() {
                Frame::Input(keys).write(&mut *core.lock())?;
            }
            if detached {
                return Ok(());
            }
        }
    })();
    match result {
        Ok(()) => End::Detached,
        Err(e) => End::Lost(e.to_string()),
    }
}

/// Whether there is something to read before `timeout`.
fn readable(file: &File, timeout: Duration) -> bool {
    let mut poll = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: a valid array of one element.
    unsafe { libc::poll(&mut poll, 1, timeout.as_millis() as i32) != 0 }
}

fn show(mut core: UnixStream) -> End {
    loop {
        let result = match Frame::read(&mut core) {
            Ok(Some(Frame::Output(bytes))) => screen::draw(&bytes),
            Ok(Some(Frame::Screen(bytes))) => screen::redraw(&bytes),
            Ok(Some(Frame::Exit(code))) => return End::Exited(code),
            // Another client set a size; this terminal keeps its own.
            Ok(Some(Frame::Size(_) | Frame::Message(_) | Frame::Input(_))) => Ok(()),
            Ok(None) => return End::Lost("it closed the connection".into()),
            Err(e) => return End::Lost(format!("{e:#}")),
        };
        if let Err(e) = result {
            return End::Lost(format!("writing to the terminal: {e}"));
        }
    }
}
