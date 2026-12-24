//! The user's terminal while it shows a session, and leaving it as it was.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::panic;
use std::sync::OnceLock;
use std::time::Duration;

use bc_proto::Size;
use parking_lot::Mutex;

use super::filter::Filter;

/// Turns off what a program may have turned on, except the alternate screen.
/// It starts by ending a string that was cut, and the kitty keyboard flags are
/// popped and then cleared, whoever pushed them. Moves the cursor.
const RESET: &str = concat!(
    "\x1b\\\x1b[?2026l",
    // Mouse, focus, paste, and reports of sizes and color schemes.
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1015l\x1b[?1016l",
    "\x1b[?1004l\x1b[?2004l\x1b[?2031l\x1b[?2048l",
    // Keyboard.
    "\x1b[<99u\x1b[=0u\x1b[>4m\x1b[?1l\x1b>",
    // How text is written: insert, new line, origin, margins, wrap, charset.
    "\x1b[4l\x1b[20l\x1b[?6l\x1b[r\x1b[?7h\x1b[?1007h\x1b(B\x0f",
    // Colors, cursor, link, style.
    "\x1b]104\x1b\\\x1b]110\x1b\\\x1b]111\x1b\\\x1b]112\x1b\\",
    "\x1b[0 q\x1b[?25h\x1b]8;;\x1b\\\x1b[0m",
);

const LEAVE_ALTERNATE: &str = "\x1b[?1049l";
const TO_BOTTOM: &str = "\x1b[999;1H";

struct Screen {
    out: File,
    filter: Filter,
}

/// Global because a panic in any thread has to restore the terminal. `None`
/// when it is not ours: nothing is drawn after restoring it.
static SCREEN: Mutex<Option<Screen>> = Mutex::new(None);
static ORIGINAL: OnceLock<libc::termios> = OnceLock::new();

/// Restores the terminal when dropped.
pub struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        restore(false);
    }
}

pub fn enter(size: Size) -> io::Result<Restore> {
    // SAFETY: the kernel fills the struct, which has no invalid values.
    let original = unsafe {
        let mut termios = std::mem::zeroed();
        check(libc::tcgetattr(libc::STDIN_FILENO, &mut termios))?;
        termios
    };
    let _ = ORIGINAL.set(original);
    // Unbuffered: programs send whole screens in one write.
    let mut out = File::from(io::stdout().as_fd().try_clone_to_owned()?);

    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore(false);
        previous(info);
        // The panic may be in a thread that nobody waits for.
        std::process::exit(101);
    }));
    let restore = Restore;
    let mut raw = original;
    // SAFETY: a valid termios.
    unsafe {
        libc::cfmakeraw(&mut raw);
        check(libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw))?;
    }
    // Saves the title, and scrolls what was on the screen into the history,
    // because the session's screen replaces it.
    write!(out, "\x1b[22;0t{TO_BOTTOM}{}", "\n".repeat(size.rows.into()))?;
    *SCREEN.lock() = Some(Screen { out, filter: Filter::default() });
    Ok(restore)
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Writes the session's output.
pub fn draw(bytes: &[u8]) -> io::Result<()> {
    match &mut *SCREEN.lock() {
        Some(screen) => {
            let bytes = screen.filter.feed(bytes);
            screen.out.write_all(&bytes)
        }
        None => Ok(()),
    }
}

/// Starts over with a dump of the session's screen.
pub fn redraw(dump: &[u8]) -> io::Result<()> {
    if let Some(screen) = &mut *SCREEN.lock() {
        let mut bytes = leave_modes(screen.filter.alternate).into_bytes();
        bytes.extend(b"\x1b[H\x1b[2J");
        screen.filter = Filter::default();
        bytes.extend(screen.filter.feed(dump));
        screen.out.write_all(&bytes)?;
    }
    Ok(())
}

/// Leaves the terminal as it was. Only the first call does something. `ended`:
/// the program finished, so the cursor is where it wanted.
pub fn restore(ended: bool) {
    let Some(original) = ORIGINAL.get() else { return };
    // SAFETY: a valid termios.
    let set = |when| unsafe { libc::tcsetattr(libc::STDIN_FILENO, when, original) };
    let Some(mut screen) = SCREEN.try_lock_for(Duration::from_secs(1)) else {
        // Someone is stuck writing to a terminal that does not read, or
        // panicked while writing. Waiting for the output could be forever.
        set(libc::TCSANOW);
        if writable() {
            let _ = io::stdout().write_all(leave(true, false).as_bytes()).and_then(|()| io::stdout().flush());
        }
        return;
    };
    match screen.take() {
        Some(mut screen) => {
            let written = screen.out.write_all(leave(screen.filter.alternate, ended).as_bytes());
            // Drops what was typed and not read, such as the release of the
            // keys that detached.
            set(if written.is_ok() { libc::TCSAFLUSH } else { libc::TCSANOW });
        }
        None => drop(set(libc::TCSANOW)),
    }
}

fn writable() -> bool {
    let mut poll = libc::pollfd { fd: libc::STDOUT_FILENO, events: libc::POLLOUT, revents: 0 };
    // SAFETY: a valid array of one element.
    unsafe { libc::poll(&mut poll, 1, 0) == 1 && poll.revents & libc::POLLOUT != 0 }
}

fn leave_modes(alternate: bool) -> String {
    if alternate {
        // Twice: each screen has its own kitty keyboard flags.
        format!("{RESET}{LEAVE_ALTERNATE}{RESET}")
    } else {
        RESET.into()
    }
}

fn leave(alternate: bool, ended: bool) -> String {
    let modes = leave_modes(alternate);
    let title = "\x1b[23;0t";
    if ended && !alternate {
        format!("\x1b7{modes}\x1b8{title}\r\n")
    } else {
        // Below everything, or the prompt would be in the middle of it.
        format!("{modes}{title}{TO_BOTTOM}\r\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_alternate_screen_only_if_it_is_there() {
        // On the main one it would move the cursor.
        assert!(!leave(false, true).contains("1049"));
        assert!(!leave(false, false).contains("1049"));
        assert_eq!(leave(true, true).matches(LEAVE_ALTERNATE).count(), 1);
        assert_eq!(leave(true, true).matches("\x1b[=0u").count(), 2);
    }

    #[test]
    fn the_cursor_stays_only_after_a_program_that_ended() {
        assert!(leave(false, true).starts_with("\x1b7"));
        assert!(!leave(false, true).contains(TO_BOTTOM));
        assert!(leave(false, false).contains(TO_BOTTOM));
        assert!(leave(true, true).contains(TO_BOTTOM));
    }
}
