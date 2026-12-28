//! A child process with a group of its own. Whatever it does, reading it never
//! blocks for longer than asked, and when it is ended nothing of
//! its group, nor anything that descends from it, outlives it.

use std::collections::BTreeSet;
use std::io::{ErrorKind, Read, Write};
use std::mem;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::command::Tree;
use crate::guardian;

/// Lines may carry whole images; beyond this they are skipped.
pub(crate) const LINE_MAX: usize = 16 << 20;
/// Messages that wait to be read. Then the child waits, as with any full pipe.
const QUEUE: usize = 8;
/// Its output may be open after it exits, held by what it left running. This
/// long without any means that there is nothing more of its own.
const QUIET: Duration = Duration::from_millis(200);
/// What it left running may finish writing for this long. Then it is killed.
const LEFTOVERS: Duration = Duration::from_secs(1);
/// Some may have left the group, and never stop writing.
const LINGER: Duration = Duration::from_secs(10);

/// What the threads of a process report.
pub(crate) enum Signal {
    Message(Message),
    Closed,
    Exited,
    /// Look around: something else changed.
    Wake,
}

pub(crate) enum Message {
    /// A line without its end, or text as it comes; see [`Framing`].
    Stdout(Vec<u8>),
    /// A line of stdout that is too long.
    Skipped,
    Stderr(Vec<u8>),
    /// The user answered a permission request.
    Decision {
        id: Value,
        allow: bool,
    },
}

pub(crate) enum Received {
    Message(Message),
    /// The time is up, or something else changed.
    Nothing,
    /// It exited and there is no more output.
    Ended,
}

#[derive(Clone, Copy)]
pub(crate) enum Framing {
    Lines,
    /// As soon as it is written, without breaking characters.
    Text,
}

pub(crate) struct Process {
    child: Child,
    signals: Receiver<Signal>,
    sender: SyncSender<Signal>,
    /// Written by a thread: a child that does not read would block us.
    stdin: Option<Sender<Vec<u8>>>,
    /// Of stdout and stderr.
    open: u8,
    exited: Option<Instant>,
    /// Set once it was waited for. Before that, its pid cannot be reused.
    status: Option<ExitStatus>,
    /// From asking it to end to killing it.
    grace: Duration,
    /// What descends from it, taken while it ran.
    tree: Option<Tree>,
}

impl Process {
    pub fn spawn(command: &mut Command, framing: Framing, grace: Duration) -> Result<Self> {
        if let Some(dir) = command.get_current_dir() {
            // Otherwise it looks as if the command did not exist.
            ensure!(dir.is_dir(), "the directory {} does not exist", dir.display());
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .with_context(|| format!("cannot run {}", command.get_program().to_string_lossy()))?;
        guardian::started(child.id());
        let (sender, signals) = sync_channel(QUEUE);
        let (stdin, input) = channel::<Vec<u8>>();
        if let Some(mut pipe) = child.stdin.take() {
            // Ends when `stdin` is dropped or the child does not want more.
            thread::spawn(move || input.iter().all(|bytes| pipe.write_all(&bytes).is_ok()));
        }
        if let Some(pipe) = child.stdout.take() {
            let sender = sender.clone();
            thread::spawn(move || match framing {
                Framing::Lines => read_lines(pipe, LINE_MAX, &sender),
                Framing::Text => read_text(pipe, Message::Stdout, &sender),
            });
        }
        if let Some(pipe) = child.stderr.take() {
            let sender = sender.clone();
            thread::spawn(move || read_text(pipe, Message::Stderr, &sender));
        }
        watch_exit(&child, sender.clone());
        Ok(Self {
            child,
            signals,
            sender,
            stdin: Some(stdin),
            open: 2,
            exited: None,
            status: None,
            grace,
            tree: None,
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn sender(&self) -> SyncSender<Signal> {
        self.sender.clone()
    }

    pub fn write(&self, bytes: Vec<u8>) {
        if let Some(stdin) = &self.stdin {
            // If it closed its stdin, what it does next tells more.
            let _ = stdin.send(bytes);
        }
    }

    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    pub fn recv(&mut self, until: Option<Instant>) -> Received {
        loop {
            let now = Instant::now();
            let until = match self.exited {
                Some(_) if self.open == 0 => return Received::Ended,
                Some(at) if now >= at + LINGER => return Received::Ended,
                Some(at) => {
                    if now >= at + LEFTOVERS {
                        self.signal(true);
                    }
                    Some(now + QUIET)
                }
                None => until,
            };
            let signal = match until {
                Some(until) => self.signals.recv_timeout(until.saturating_duration_since(now)).ok(),
                None => self.signals.recv().ok(),
            };
            match signal {
                Some(Signal::Message(message)) => return Received::Message(message),
                Some(Signal::Closed) => self.open -= 1,
                Some(Signal::Exited) => self.exited = Some(Instant::now()),
                None if self.exited.is_some() => return Received::Ended,
                None | Some(Signal::Wake) => return Received::Nothing,
            }
        }
    }

    /// Waits for its exit, ignoring its output. False if it takes longer.
    pub fn wait(&mut self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while self.exited.is_none() {
            let left = until.saturating_duration_since(Instant::now());
            match self.signals.recv_timeout(left) {
                Ok(Signal::Exited) => self.exited = Some(Instant::now()),
                Ok(Signal::Closed) => self.open -= 1,
                Ok(_) if !left.is_zero() => {}
                _ => return false,
            }
        }
        true
    }

    /// Remembers what descends from it, to end it with it. To be called before
    /// anything that may make it exit.
    pub fn remember_tree(&mut self) {
        if self.exited.is_none() {
            self.tree = Some(Tree::of(self.pid()));
        }
    }

    /// Ends it if it still runs, and everything it left behind.
    pub fn end(&mut self) -> Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }
        if self.tree.is_none() {
            self.remember_tree();
        }
        let mut tree = self.tree.take().unwrap_or_default();
        self.close_stdin();
        let until = Instant::now() + self.grace;
        if self.exited.is_none() {
            self.signal(false);
        }
        tree.terminate();
        self.wait(self.grace);
        // What it left in other groups. Without `ps` only its group is ended.
        let _ = tree.settle(until);
        let _ = tree.kill(&mut BTreeSet::new());
        self.signal(true);
        guardian::ended(self.pid());
        let status = self.child.wait()?;
        self.status = Some(status);
        self.wait_group();
        Ok(status)
    }

    /// To the whole group. Only before `child.wait()`, while the pid is ours.
    #[cfg(unix)]
    fn signal(&self, kill: bool) {
        let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: a plain system call.
        unsafe { libc::killpg(self.pid() as libc::pid_t, signal) };
    }

    /// Until the system is done with the processes that were killed.
    #[cfg(unix)]
    fn wait_group(&self) {
        let until = Instant::now() + Duration::from_secs(1);
        // SAFETY: a plain system call; signal 0 does nothing.
        while unsafe { libc::killpg(self.pid() as libc::pid_t, 0) } == 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[cfg(not(unix))]
    fn signal(&self, kill: bool) {
        if kill {
            let mut command = Command::new("taskkill");
            command.args(["/T", "/F", "/PID", &self.pid().to_string()]);
            let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }

    #[cfg(not(unix))]
    fn wait_group(&self) {}
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// Reports the exit without waiting for the child as its parent: until then
/// the pid stays reserved, and the group can be signaled safely.
#[cfg(unix)]
fn watch_exit(child: &Child, sender: SyncSender<Signal>) {
    let pid = child.id();
    thread::spawn(move || {
        // SAFETY: `info` is plain data that waitid fills in.
        unsafe {
            let mut info: libc::siginfo_t = mem::zeroed();
            while libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) == -1
                && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted
            {}
        }
        let _ = sender.send(Signal::Exited);
    });
}

#[cfg(windows)]
fn watch_exit(child: &Child, sender: SyncSender<Signal>) {
    use std::os::windows::io::AsHandle;
    unsafe extern "system" {
        fn WaitForSingleObject(handle: std::os::windows::io::RawHandle, milliseconds: u32) -> u32;
    }
    let handle = child.as_handle().try_clone_to_owned();
    thread::spawn(move || {
        if let Ok(handle) = handle {
            // SAFETY: the handle is ours until the end of this block.
            unsafe {
                WaitForSingleObject(std::os::windows::io::AsRawHandle::as_raw_handle(&handle), u32::MAX)
            };
        }
        let _ = sender.send(Signal::Exited);
    });
}

fn read_lines(mut from: impl Read, max: usize, to: &SyncSender<Signal>) {
    let mut buffer = vec![0; 64 << 10];
    let mut line = Vec::new();
    let mut skipping = false;
    let send = |line: &mut Vec<u8>, skipping: &mut bool| {
        let line = mem::take(line);
        let message = if mem::take(skipping) { Message::Skipped } else { Message::Stdout(line) };
        to.send(Signal::Message(message)).is_ok()
    };
    while let Some(read) = read_some(&mut from, &mut buffer) {
        for piece in buffer[..read].split_inclusive(|&b| b == b'\n') {
            let text = piece.strip_suffix(b"\n").unwrap_or(piece);
            if line.len() + text.len() > max {
                skipping = true;
                line = Vec::new();
            }
            if !skipping {
                line.extend_from_slice(text);
            }
            if text.len() < piece.len() && !send(&mut line, &mut skipping) {
                return;
            }
        }
    }
    if (skipping || !line.is_empty()) && !send(&mut line, &mut skipping) {
        return;
    }
    let _ = to.send(Signal::Closed);
}

fn read_text(mut from: impl Read, message: fn(Vec<u8>) -> Message, to: &SyncSender<Signal>) {
    let mut buffer = vec![0; 64 << 10];
    let mut pending = Vec::new();
    while let Some(read) = read_some(&mut from, &mut buffer) {
        pending.extend_from_slice(&buffer[..read]);
        let rest = pending.split_off(whole_characters(&pending));
        let text = mem::replace(&mut pending, rest);
        if !text.is_empty() && to.send(Signal::Message(message(text))).is_err() {
            return;
        }
    }
    if !pending.is_empty() && to.send(Signal::Message(message(pending))).is_err() {
        return;
    }
    let _ = to.send(Signal::Closed);
}

/// None at the end, which an error also is.
fn read_some(from: &mut impl Read, buffer: &mut [u8]) -> Option<usize> {
    loop {
        match from.read(buffer) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            read => return read.ok().filter(|&n| n > 0),
        }
    }
}

/// How many bytes to take so as not to break the last character.
fn whole_characters(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(3) {
        let at = bytes.len() - back;
        let length = match bytes[at] {
            0x80..=0xBF => continue,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        return if length > back { at } else { bytes.len() };
    }
    bytes.len()
}

/// What a command prints, if it ends well and in time. At most 64 KB.
pub(crate) fn output(command: &mut Command, limit: Duration) -> Option<String> {
    let until = Instant::now() + limit;
    let mut process = Process::spawn(command, Framing::Text, Duration::ZERO).ok()?;
    process.close_stdin();
    let mut out = Vec::new();
    loop {
        match process.recv(Some(until)) {
            Received::Message(Message::Stdout(text)) if out.len() < 64 << 10 => out.extend(text),
            Received::Message(_) => {}
            Received::Nothing => return None,
            Received::Ended => break,
        }
    }
    process.end().ok()?.success().then(|| String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives what it has in reads of a few bytes.
    struct Slow<'a>(&'a [u8], usize);

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let n = self.1.min(self.0.len()).min(buffer.len());
            buffer[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    fn collect(read: impl FnOnce(&SyncSender<Signal>)) -> Vec<Option<Vec<u8>>> {
        let (tx, rx) = sync_channel(1000);
        read(&tx);
        drop(tx);
        let mut signals: Vec<_> = rx.iter().collect();
        assert!(matches!(signals.pop(), Some(Signal::Closed)));
        let message = |signal| match signal {
            Signal::Message(Message::Stdout(bytes)) => Some(bytes),
            Signal::Message(Message::Skipped) => None,
            _ => panic!("unexpected"),
        };
        signals.into_iter().map(message).collect()
    }

    #[test]
    fn lines_of_any_size() {
        let input = b"one\n\n12345678\n123456789\nafter\r\nno end";
        for size in [1, 3, 100] {
            let lines = collect(|to| read_lines(Slow(input, size), 8, to));
            let text = |s: &str| Some(s.as_bytes().to_vec());
            assert_eq!(
                lines,
                [text("one"), text(""), text("12345678"), None, text("after\r"), text("no end")],
                "reads of {size}"
            );
        }
        assert_eq!(collect(|to| read_lines(Slow(b"123456789", 2), 8, to)), [None]);
        assert_eq!(collect(|to| read_lines(Slow(b"", 2), 8, to)), []);
    }

    #[test]
    fn text_does_not_break_characters() {
        let input = "añ€😀b".as_bytes();
        for size in 1..6 {
            let chunks = collect(|to| read_text(Slow(input, size), Message::Stdout, to));
            for chunk in &chunks {
                assert!(std::str::from_utf8(chunk.as_ref().unwrap()).is_ok(), "reads of {size}");
            }
            assert_eq!(chunks.into_iter().flatten().flatten().collect::<Vec<_>>(), input);
        }
        // Not UTF-8, or cut: nothing is lost.
        for input in [&b"\xff\xfe\x80\x80\x80\x80"[..], b"a\xf0\x9f"] {
            let chunks = collect(|to| read_text(Slow(input, 1), Message::Stdout, to));
            assert_eq!(chunks.into_iter().flatten().flatten().collect::<Vec<_>>(), input);
        }
    }

    /// A shell with a job in a process group of its own, whose pid it prints.
    #[test]
    #[cfg(unix)]
    fn ending_it_ends_what_left_its_group() {
        for remember in [false, true] {
            let mut command = Command::new("sh");
            command.args(["-c", "set -m; sleep 300 & echo $!; read _"]);
            let mut process = Process::spawn(&mut command, Framing::Lines, Duration::from_secs(1)).unwrap();
            let Received::Message(Message::Stdout(line)) =
                process.recv(Some(Instant::now() + Duration::from_secs(5)))
            else {
                panic!("no pid")
            };
            let job: u32 = String::from_utf8(line).unwrap().parse().unwrap();
            let identity = crate::command::identity(job).expect("the job runs");
            if remember {
                // Then it exits by itself, and the link to the job is gone.
                process.remember_tree();
                process.close_stdin();
                assert!(process.wait(Duration::from_secs(5)));
            }
            process.end().unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            while crate::command::identity(job).as_ref() == Some(&identity) && Instant::now() < until {
                thread::sleep(Duration::from_millis(20));
            }
            assert_ne!(crate::command::identity(job), Some(identity), "remembered: {remember}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn output_of_a_command() {
        let run = |script: &str| {
            let limit = Duration::from_millis(400);
            output(Command::new("sh").args(["-c", script]), limit)
        };
        assert_eq!(run("echo hi; echo no >&2").as_deref(), Some("hi\n"));
        assert_eq!(run("echo hi; exit 1"), None);
        assert_eq!(run("echo hi; sleep 30"), None);
        assert!(run("head -c 1000000 /dev/zero").is_some_and(|out| out.len() < 200_000));
    }
}
