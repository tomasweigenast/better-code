use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use parking_lot::{MappedMutexGuard, Mutex, MutexGuard};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtyPair, PtySize, native_pty_system};

use crate::dump::incomplete_tail;
use crate::emulator::{Effect, Emulator, GridSize};
use crate::palette::Palette;

pub struct Spawn {
    pub command: Vec<String>,
    pub cwd: PathBuf,
    /// Added to the inherited environment.
    pub env: Vec<(String, String)>,
    pub size: GridSize,
    pub palette: Palette,
    pub scrollback: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The screen changed. Not sent again until [`Terminal::lock`] is called.
    Wake,
    Title(Option<String>),
    Copy(String),
    Bell,
    /// The process ended, with its exit code.
    Exit(u32),
}

enum Input {
    Bytes(Vec<u8>),
    /// A synchronized update is pending until this moment.
    Sync(Instant),
}

/// What someone watching a terminal receives, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Draws everything on a terminal that was just reset. Sent first, and
    /// again to a watcher that fell behind instead of what it missed.
    Screen(Vec<u8>),
    Bytes(Arc<[u8]>),
    /// The size of what follows.
    Size(GridSize),
    /// The process ended; nothing follows.
    Exit(u32),
}

/// Reads (of up to 64 KB) that a watcher can be behind.
const WATCHER_QUEUE: usize = 64;

struct Subscriber {
    id: u64,
    queue: SyncSender<Output>,
    history: usize,
    /// Missed something: needs a new screen.
    behind: bool,
    /// Its screen was sent during a full-screen program, so it does not have
    /// what comes back when the program ends.
    lacks_main: bool,
}

struct Screen {
    emulator: Emulator,
    subscribers: Vec<Subscriber>,
    next_id: u64,
    exit: Option<u32>,
}

impl Screen {
    /// Sends to every watcher what was just applied to the emulator.
    fn publish(&mut self, output: Output) {
        let Self { emulator, subscribers, .. } = self;
        subscribers.retain_mut(|s| {
            if s.lacks_main && !emulator.alternate_screen() {
                s.behind = true;
            }
            s.behind |= match s.behind {
                true => return s.catch_up(emulator),
                false => match s.queue.try_send(output.clone()) {
                    Ok(()) => false,
                    Err(TrySendError::Full(_)) => true,
                    Err(TrySendError::Disconnected(_)) => return false,
                },
            };
            true
        });
    }

    /// Whether that watcher was behind and got a new screen.
    fn catch_up(&mut self, id: u64) -> bool {
        let Self { emulator, subscribers, .. } = self;
        let behind = subscribers.iter_mut().find(|s| s.id == id && s.behind);
        behind.is_some_and(|s| s.catch_up(emulator) && !s.behind)
    }
}

impl Subscriber {
    /// Sends a new screen if there is room. False if the watcher is gone.
    fn catch_up(&mut self, emulator: &Emulator) -> bool {
        match self.queue.try_send(Output::Size(emulator.size())) {
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(_)) => return true,
            Ok(()) => {}
        }
        if self.queue.try_send(Output::Screen(emulator.dump(self.history))).is_ok() {
            self.behind = false;
            self.lacks_main = emulator.alternate_screen();
        }
        true
    }
}

/// Follows a terminal's output from now on. Dropping it stops.
pub struct Watcher {
    id: u64,
    screen: Arc<Mutex<Screen>>,
    queue: Receiver<Output>,
    ended: bool,
}

impl Iterator for Watcher {
    type Item = Output;

    /// Waits for the next output; `None` when there is no more.
    fn next(&mut self) -> Option<Output> {
        while !self.ended {
            if let Ok(output) = self.queue.try_recv() {
                self.ended = matches!(output, Output::Exit(_));
                return Some(output);
            }
            // The queue has room now for what did not fit. Without this, it
            // would only come with the next output, or never.
            let mut screen = self.screen.lock();
            if screen.catch_up(self.id) {
                continue;
            }
            // Something may have come before we had the lock, and it goes before
            // the end. From here on nothing can.
            if let Ok(output) = self.queue.try_recv() {
                self.ended = matches!(output, Output::Exit(_));
                return Some(output);
            }
            if screen.subscribers.iter().all(|s| s.id != self.id) {
                return None; // stopped
            }
            if let Some(code) = screen.exit {
                self.ended = true;
                return Some(Output::Exit(code));
            }
            drop(screen);
            let output = self.queue.recv().ok()?;
            self.ended = matches!(output, Output::Exit(_));
            return Some(output);
        }
        None
    }
}

impl Watcher {
    /// Something that can end this from another thread.
    pub fn stopper(&self) -> Stopper {
        Stopper { id: self.id, screen: self.screen.clone() }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stopper().stop();
    }
}

/// See [`Watcher::stopper`].
pub struct Stopper {
    id: u64,
    screen: Arc<Mutex<Screen>>,
}

impl Stopper {
    /// The watcher ends after what is already in its queue.
    pub fn stop(&self) {
        self.screen.lock().subscribers.retain(|s| s.id != self.id);
    }
}

type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// A process on a PTY and its screen. Dropping it kills the process.
pub struct Terminal {
    screen: Arc<Mutex<Screen>>,
    awake: Arc<AtomicBool>,
    input: Sender<Input>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pid: Option<u32>,
}

/// Variables of the process that launched us that must not reach a terminal:
/// they make a nested claude or bcode act as part of the outer session.
fn is_foreign(var: &str) -> bool {
    var == "CLAUDECODE"
        || var.starts_with("CLAUDE_CODE_")
        || var.starts_with("BC_")
        || matches!(var, "TERM_PROGRAM" | "TERM_PROGRAM_VERSION" | "TERM_SESSION_ID" | "TMUX" | "TMUX_PANE")
}

impl Terminal {
    /// Starts the process. `sink` is called from background threads.
    pub fn spawn(spec: Spawn, sink: impl Fn(Event) + Send + Sync + 'static) -> Result<Self> {
        let sink: Sink = Arc::new(sink);
        // Checked here because the error of a missing directory would blame
        // the command instead.
        anyhow::ensure!(spec.cwd.is_dir(), "{} is not a directory", spec.cwd.display());
        let program = spec.command.first().context("empty command")?;
        let mut command = CommandBuilder::new(program);
        command.args(&spec.command[1..]);
        command.cwd(&spec.cwd);
        for (key, _) in std::env::vars_os() {
            if key.to_str().is_some_and(is_foreign) {
                command.env_remove(key);
            }
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("TERM_PROGRAM", "better-code");
        // Apps opened from Finder have no locale, and programs then assume ASCII.
        if ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|v| std::env::var_os(v).is_none()) {
            command.env("LANG", "en_US.UTF-8");
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }

        let pair = open_pty(spec.size)?;
        let mut child = pair.slave.spawn_command(command).with_context(|| format!("starting {program}"))?;
        drop(pair.slave);
        let reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let emulator = Emulator::new(spec.size, spec.palette, spec.scrollback);
        let screen =
            Arc::new(Mutex::new(Screen { emulator, subscribers: Vec::new(), next_id: 0, exit: None }));
        let awake = Arc::new(AtomicBool::new(false));
        let (input, inputs) = channel();
        let shared = Shared { screen: screen.clone(), awake: awake.clone(), input: input.clone(), sink };
        let terminal = Self {
            screen,
            awake,
            input,
            master: Mutex::new(pair.master),
            killer: Mutex::new(child.clone_killer()),
            pid: child.process_id(),
        };

        let (drained_tx, drained) = channel::<()>();
        let s = shared.clone();
        thread::Builder::new().name("pty-read".into()).spawn(move || {
            s.read(reader);
            drop(drained_tx);
        })?;
        // Holds no sender of its own, so it ends with the terminal.
        let s = shared.weak();
        thread::Builder::new().name("pty-write".into()).spawn(move || s.write(writer, inputs))?;
        thread::Builder::new().name("pty-wait".into()).spawn(move || {
            let code = child.wait().map_or(1, |s| s.exit_code());
            // Let the last output through first. Bounded: a background
            // process may keep the terminal open.
            let _ = drained.recv_timeout(Duration::from_secs(2));
            let mut screen = shared.screen.lock();
            screen.exit = Some(code);
            // Wakes the watchers that wait. The rest find it when they finish
            // their queues.
            for s in screen.subscribers.iter().filter(|s| !s.behind) {
                let _ = s.queue.try_send(Output::Exit(code));
            }
            drop(screen);
            (shared.sink)(Event::Exit(code));
        })?;
        Ok(terminal)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The screen. Locking it allows the next [`Event::Wake`].
    pub fn lock(&self) -> MappedMutexGuard<'_, Emulator> {
        self.awake.store(false, Ordering::Release);
        MutexGuard::map(self.screen.lock(), |s| &mut s.emulator)
    }

    /// Follows the output. First comes the size and the screen as it is now,
    /// with up to `history` lines above it.
    pub fn watch(&self, history: usize) -> Watcher {
        let (tx, queue) = sync_channel(WATCHER_QUEUE);
        let mut guard = self.screen.lock();
        let screen = &mut *guard;
        // A synchronized update in progress is not on the screen yet.
        if screen.emulator.sync_deadline().is_some() {
            screen.emulator.end_sync();
        }
        let id = screen.next_id;
        screen.next_id += 1;
        let mut subscriber = Subscriber { id, queue: tx, history, behind: true, lacks_main: false };
        subscriber.catch_up(&screen.emulator);
        screen.subscribers.push(subscriber);
        drop(guard);
        Watcher { id, screen: self.screen.clone(), queue, ended: false }
    }

    /// Queues input for the process; never blocks.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            let _ = self.input.send(Input::Bytes(bytes));
        }
    }

    pub fn resize(&self, size: GridSize) {
        let mut screen = self.screen.lock();
        if size.cols == 0 || size.rows == 0 || screen.emulator.size() == size {
            return;
        }
        // The emulator first: output that follows the resize must find it done.
        screen.emulator.resize(size);
        screen.publish(Output::Size(size));
        drop(screen);
        let _ = self.master.lock().resize(pty_size(size));
    }

    /// Changes the colors, also for the program if it follows them.
    pub fn set_palette(&self, palette: Palette) {
        if let Some(report) = self.screen.lock().emulator.set_palette(palette) {
            self.write(report);
        }
    }

    /// Ends every watcher, without telling them how the process ends.
    pub fn stop_watchers(&self) {
        self.screen.lock().subscribers.clear();
    }

    /// The exit code, if the process ended.
    pub fn exit(&self) -> Option<u32> {
        self.screen.lock().exit
    }

    /// Asks the process to end (SIGHUP, as when a terminal is closed).
    pub fn kill(&self) {
        // Its id may belong to another process after it ends.
        if self.exit().is_none() {
            let _ = self.killer.lock().kill();
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Opening fails now and then on macOS when others are opening one too.
fn open_pty(size: GridSize) -> Result<PtyPair> {
    let mut tries = 0;
    loop {
        match native_pty_system().openpty(pty_size(size)) {
            Err(_) if tries < 10 => {
                tries += 1;
                thread::sleep(Duration::from_millis(5 * tries));
            }
            result => return result.context("opening a terminal"),
        }
    }
}

fn pty_size(s: GridSize) -> PtySize {
    PtySize {
        rows: s.rows,
        cols: s.cols,
        pixel_width: s.cols.saturating_mul(s.cell_width),
        pixel_height: s.rows.saturating_mul(s.cell_height),
    }
}

#[derive(Clone)]
struct Shared {
    screen: Arc<Mutex<Screen>>,
    awake: Arc<AtomicBool>,
    input: Sender<Input>,
    sink: Sink,
}

impl Shared {
    fn read(&self, mut reader: Box<dyn Read + Send>) {
        let mut buf = vec![0; 64 << 10];
        let mut kept = 0; // bytes at the start of `buf` from the last read
        loop {
            let n = match reader.read(&mut buf[kept..]) {
                Ok(0) => break,
                Ok(n) => kept + n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break, // EIO: the process closed the terminal
            };
            let whole = n - incomplete_tail(&buf[..n]);
            if whole > 0 {
                self.output(&buf[..whole]);
            }
            buf.copy_within(whole..n, 0);
            kept = n - whole;
        }
        if kept > 0 {
            self.output(&buf[..kept]);
        }
    }

    fn output(&self, bytes: &[u8]) {
        let mut screen = self.screen.lock();
        let effects = screen.emulator.feed(bytes);
        let deadline = screen.emulator.sync_deadline();
        if !screen.subscribers.is_empty() {
            screen.publish(Output::Bytes(bytes.into()));
        }
        // Fair, so a flood of output cannot keep the UI waiting.
        MutexGuard::unlock_fair(screen);
        for reply in deliver(effects, &self.sink) {
            let _ = self.input.send(Input::Bytes(reply));
        }
        match deadline {
            Some(at) => drop(self.input.send(Input::Sync(at))),
            None => wake(&self.awake, &self.sink),
        }
    }

    fn weak(&self) -> Writer {
        Writer { screen: self.screen.clone(), awake: self.awake.clone(), sink: self.sink.clone() }
    }
}

fn wake(awake: &AtomicBool, sink: &Sink) {
    if !awake.swap(true, Ordering::AcqRel) {
        sink(Event::Wake);
    }
}

/// Sends the effects for the UI and returns the replies for the process.
fn deliver(effects: Vec<Effect>, sink: &Sink) -> Vec<Vec<u8>> {
    let mut replies = Vec::new();
    for effect in effects {
        match effect {
            Effect::Reply(bytes) => replies.push(bytes),
            Effect::Title(title) => sink(Event::Title(title)),
            Effect::Copy(text) => sink(Event::Copy(text)),
            Effect::Bell => sink(Event::Bell),
        }
    }
    replies
}

struct Writer {
    screen: Arc<Mutex<Screen>>,
    awake: Arc<AtomicBool>,
    sink: Sink,
}

impl Writer {
    fn write(&self, mut writer: Box<dyn Write + Send>, inputs: Receiver<Input>) {
        let mut deadline: Option<Instant> = None;
        loop {
            let next = match deadline {
                Some(at) => inputs.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match next {
                Ok(Input::Bytes(bytes)) => {
                    if writer.write_all(&bytes).and_then(|()| writer.flush()).is_err() {
                        return;
                    }
                }
                Ok(Input::Sync(at)) => deadline = Some(at),
                Err(RecvTimeoutError::Timeout) => {
                    deadline = None;
                    let mut screen = self.screen.lock();
                    let emulator = &mut screen.emulator;
                    // It may have ended, or a new one begun, meanwhile.
                    match emulator.sync_deadline() {
                        Some(at) if at > Instant::now() => deadline = Some(at),
                        Some(_) => {
                            let effects = emulator.end_sync();
                            drop(screen);
                            for reply in deliver(effects, &self.sink) {
                                let _ = writer.write_all(&reply);
                            }
                            wake(&self.awake, &self.sink);
                        }
                        None => {}
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn spawn(command: &[&str]) -> (Terminal, Receiver<Event>) {
        let (tx, rx) = channel();
        let terminal = Terminal::spawn(
            Spawn {
                command: command.iter().map(|s| s.to_string()).collect(),
                cwd: std::env::temp_dir(),
                env: vec![("BC_TEST".into(), "sí".into())],
                size: GridSize::new(40, 5),
                palette: Palette::DARK,
                scrollback: 100,
            },
            move |event| drop(tx.send(event)),
        )
        .unwrap();
        (terminal, rx)
    }

    fn text(terminal: &Terminal) -> String {
        let frame = terminal.lock().frame(true);
        let rows =
            frame.rows.iter().map(|r| r.runs.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" "));
        rows.collect::<Vec<_>>().join("\n")
    }

    fn wait_for(terminal: &Terminal, want: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !text(terminal).contains(want) {
            assert!(Instant::now() < end, "no {want:?} in {:?}", text(terminal));
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_exit(events: &Receiver<Event>) -> u32 {
        loop {
            if let Event::Exit(code) = events.recv_timeout(Duration::from_secs(5)).expect("no exit") {
                return code;
            }
        }
    }

    /// What `next` returns if `happens` comes right after it saw an empty queue.
    fn next_during(happens: impl FnOnce(&mut Screen)) -> Vec<Output> {
        let (terminal, _events) = spawn(&["cat"]);
        let mut watcher = terminal.watch(0);
        assert!(matches!(watcher.next(), Some(Output::Size(_))));
        assert!(matches!(watcher.next(), Some(Output::Screen(_))));
        let mut screen = terminal.screen.lock();
        let rest = thread::spawn(move || watcher.collect());
        // It is now waiting for the lock.
        thread::sleep(Duration::from_millis(50));
        happens(&mut screen);
        drop(screen);
        rest.join().unwrap()
    }

    #[test]
    fn the_last_output_comes_before_the_end() {
        let last = Output::Bytes(b"last".as_slice().into());
        let seen = next_during(|screen| {
            screen.publish(last.clone());
            screen.exit = Some(7);
            screen.publish(Output::Exit(7));
        });
        assert_eq!(seen, [last.clone(), Output::Exit(7)]);
        let seen = next_during(|screen| {
            screen.publish(last.clone());
            screen.subscribers.clear();
        });
        assert_eq!(seen, [last]);
    }

    #[test]
    fn echoes_input() {
        let (t, _events) = spawn(&["cat"]);
        t.write("ñandú\r");
        wait_for(&t, "ñandú\nñandú");
    }

    #[test]
    fn exit_code_after_the_last_output() {
        let (t, events) = spawn(&["sh", "-c", "echo $BC_TEST $TERM; exit 3"]);
        assert_eq!(wait_exit(&events), 3);
        assert!(text(&t).contains("sí xterm-256color"), "{:?}", text(&t));
    }

    #[test]
    fn resize_reaches_the_process() {
        let (t, _events) =
            spawn(&["sh", "-c", "trap 'stty size' WINCH; echo ready; while :; do sleep 0.05; done"]);
        wait_for(&t, "ready");
        t.resize(GridSize::new(70, 12));
        wait_for(&t, "12 70");
    }

    #[test]
    fn unfinished_synchronized_update_is_shown() {
        let (t, _events) = spawn(&["sh", "-c", "printf '\\033[?2026hhola'; sleep 5"]);
        wait_for(&t, "hola");
    }

    #[test]
    fn kill_ends_it() {
        let (t, events) = spawn(&["sleep", "60"]);
        t.kill();
        assert_ne!(wait_exit(&events), 0);
    }

    /// A copy of the screen, as a client keeps it.
    fn follow(watcher: &mut Watcher, until: impl Fn(&Emulator, &Output) -> bool) -> Emulator {
        let mut copy = Emulator::new(GridSize::new(40, 5), Palette::DARK, 100);
        for output in watcher.by_ref() {
            match &output {
                Output::Size(size) => copy.resize(*size),
                Output::Screen(bytes) => {
                    copy = Emulator::new(copy.size(), Palette::DARK, 100);
                    copy.feed(bytes);
                }
                Output::Bytes(bytes) => drop(copy.feed(bytes)),
                Output::Exit(_) => {}
            }
            if until(&copy, &output) {
                break;
            }
        }
        copy
    }

    #[test]
    fn watchers_see_what_was_there_and_what_comes() {
        let (t, _events) = spawn(&["cat"]);
        t.write("antes\r");
        wait_for(&t, "antes\nantes");
        let mut first = t.watch(100);
        t.resize(GridSize::new(50, 6));
        t.write("después\r");
        let copy = follow(&mut first, |copy, _| copy.text(0).matches("después").count() == 2);
        assert_eq!(copy.size(), GridSize::new(50, 6));
        assert_eq!(copy.frame(true), t.lock().frame(true));
        let late = follow(&mut t.watch(100), |_, o| matches!(o, Output::Screen(_)));
        assert_eq!(late.frame(true), t.lock().frame(true));
    }

    #[test]
    fn a_watcher_can_be_stopped_while_it_waits() {
        let (t, events) = spawn(&["cat"]);
        let watcher = t.watch(0);
        let stopper = watcher.stopper();
        let waiting = thread::spawn(move || watcher.count());
        let mut late = t.watch(0);
        thread::sleep(Duration::from_millis(50));
        stopper.stop();
        assert_eq!(waiting.join().unwrap(), 2); // the size and the screen

        t.stop_watchers();
        t.kill();
        wait_exit(&events);
        assert!(late.all(|o| !matches!(o, Output::Exit(_))));
    }

    #[test]
    fn a_slow_watcher_ends_up_with_the_same_screen() {
        let (t, events) = spawn(&["sh", "-c", "sleep 0.2; seq 1 400000; echo fin"]);
        let mut slow = t.watch(20);
        wait_for(&t, "fin");
        let copy = follow(&mut slow, |copy, _| copy.text(0).contains("fin"));
        assert_eq!(copy.text(0), t.lock().text(0));
        assert_eq!(wait_exit(&events), 0);
        assert_eq!(slow.next(), Some(Output::Exit(0)));
        assert_eq!(slow.next(), None);
        // Whoever comes after the end sees the last screen and the exit.
        let mut late = t.watch(0);
        assert!(follow(&mut late, |_, o| matches!(o, Output::Exit(0))).text(0).contains("fin"));
        assert_eq!(late.next(), None);
    }

    #[test]
    fn the_main_screen_comes_back_after_a_full_screen_program() {
        let script = "echo principal; printf '\\033[?1049halterna'; read x; printf '\\033[?1049l'; read x";
        let (t, _events) = spawn(&["sh", "-c", script]);
        wait_for(&t, "alterna");
        let mut watcher = t.watch(100);
        t.write("\r");
        follow(&mut watcher, |copy, _| copy.text(0).contains("principal"));
    }

    #[test]
    fn missing_directory_is_reported_as_such() {
        let spec = Spawn {
            command: vec!["cat".into()],
            cwd: "/no/existe".into(),
            env: vec![],
            size: GridSize::new(10, 2),
            palette: Palette::DARK,
            scrollback: 0,
        };
        let err = Terminal::spawn(spec, |_| {}).err().unwrap().to_string();
        assert!(err.contains("/no/existe is not a directory"), "{err}");
    }
}
