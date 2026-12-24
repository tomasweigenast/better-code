//! `bcode` in a real terminal: a PTY whose other side is the test.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::{Frame, Reply, Request, Size};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde_json::json;

use crate::fake::{Core, home, write};

const LIMIT: Duration = Duration::from_secs(10);

pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    keys: Box<dyn Write + Send>,
    output: Receiver<Vec<u8>>,
    seen: String,
    /// Keeps the terminal and its modes after `bcode` ends.
    slave: File,
    before: Modes,
}

/// The flags of a terminal: input, output, control and local.
type Modes = [libc::tcflag_t; 4];

fn modes(terminal: &File) -> Modes {
    let t = unsafe {
        let mut t = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &mut t), 0);
        t
    };
    // PENDIN is a note of the kernel, not a mode.
    [t.c_iflag, t.c_oflag, t.c_cflag, t.c_lflag & !libc::PENDIN]
}

impl Terminal {
    pub fn run(core: &Core, args: &[&str]) -> Self {
        Self::run_in(core, Path::new("/"), args, &[])
    }

    fn run_in(core: &Core, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
        let size = PtySize { rows: 24, cols: 80, pixel_width: 800, pixel_height: 480 };
        let pair = native_pty_system().openpty(size).unwrap();
        let slave = File::options().read(true).write(true).open(pair.master.tty_name().unwrap()).unwrap();
        let before = modes(&slave);
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_bcode"));
        command.args(args);
        command.cwd(dir);
        // macOS disconnects a terminal when the process it controls ends, and
        // its modes could not be checked.
        command.set_controlling_tty(false);
        command.env("BC_HOME", core.home.path());
        command.env_remove("BC_SESSION");
        for (key, value) in env {
            command.env(key, value);
        }
        let child = pair.slave.spawn_command(command).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let (tx, output) = channel();
        thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                let _ = tx.send(buf[..n].to_vec());
            }
        });
        let keys = pair.master.take_writer().unwrap();
        Self { master: pair.master, child, keys, output, seen: String::new(), slave, before }
    }

    /// Waits until this is printed; returns everything up to it.
    #[track_caller]
    pub fn wait_for(&mut self, text: &str) -> String {
        let end = Instant::now() + LIMIT;
        loop {
            if let Some(i) = self.seen.find(text) {
                let rest = self.seen.split_off(i + text.len());
                return std::mem::replace(&mut self.seen, rest);
            }
            match self.output.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(bytes) => self.seen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(e) => panic!("{e}: no {text:?} in {:?}", self.seen),
            }
        }
    }

    pub fn press(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
        self.keys.flush().unwrap();
    }

    fn signal(&self, signal: i32) {
        unsafe { libc::kill(self.child.process_id().unwrap() as i32, signal) };
    }

    fn is_raw(&self) -> bool {
        modes(&self.slave) != self.before
    }

    /// The exit code and the rest of the output. The terminal must be as it
    /// was at first.
    #[track_caller]
    pub fn finish(mut self) -> (u32, String) {
        let end = Instant::now() + LIMIT;
        let code = loop {
            // Read meanwhile, or its last writes could block it.
            match self.output.recv_timeout(Duration::from_millis(50)) {
                Ok(bytes) => self.seen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(RecvTimeoutError::Disconnected) => panic!("the terminal is gone"),
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(status) = self.child.try_wait().unwrap() {
                        break status.exit_code();
                    }
                }
            }
            if Instant::now() > end {
                self.child.kill().unwrap();
                panic!("still running: {:?}", self.seen);
            }
        };
        assert_eq!(modes(&self.slave), self.before);
        (code, self.seen)
    }
}

#[track_caller]
fn assert_modes_off(output: &str) {
    for mode in ["[?1000l", "[?1006l", "[?1004l", "[?2004l", "[=0u", "[?25h", "[0 q"] {
        assert!(output.contains(&format!("\x1b{mode}")), "no {mode:?} in {output:?}");
    }
}

/// A core whose session shows `screen` and passes to the test what it gets.
fn core_showing(screen: &'static str) -> (Core, Receiver<Frame>) {
    let (tx, frames) = channel();
    let core = Core::attaching(move |mut stream| {
        write(&mut stream, Frame::Size(Size::default()));
        write(&mut stream, Frame::Screen(screen.into()));
        while let Ok(Some(frame)) = Frame::read(&mut stream) {
            let _ = tx.send(frame);
        }
        let _ = tx.send(Frame::Exit(0)); // the client closed the connection
    });
    (core, frames)
}

#[test]
fn shows_the_session_and_ends_with_its_code() {
    let core = Core::attaching(|mut stream| {
        write(&mut stream, Frame::Screen("SCREEN\x1b[?1000h".into()));
        write(&mut stream, Frame::Output("\x1b[31mred\x1b[c\x1b]11;?\x07\x1b[6n!".into()));
        // A long string, cut anywhere.
        write(&mut stream, Frame::Output("\x1b]52;c;aaaa".into()));
        write(&mut stream, Frame::Output("bbbb\x07".into()));
        // A new screen, because this client fell behind.
        write(&mut stream, Frame::Screen("AGAIN".into()));
        write(&mut stream, Frame::Exit(7));
    });
    let mut terminal = Terminal::run(&core, &["attach", "k3f9"]);
    let start = terminal.wait_for("SCREEN");
    assert!(start.ends_with("\x1b[H\x1b[2JSCREEN"), "{start:?}");
    terminal.wait_for("\x1b[?1000h\x1b[31mred!\x1b]52;c;aaaabbbb\x07");
    let reset = terminal.wait_for("AGAIN");
    assert_modes_off(&reset);
    assert!(reset.ends_with("\x1b[H\x1b[2JAGAIN"), "{reset:?}");
    let (code, rest) = terminal.finish();
    assert_eq!(code, 7);
    assert_modes_off(&rest);
    assert!(rest.ends_with("[session k3f9 ended]\r\n"), "{rest:?}");
    let size = json!({"cols": 80, "rows": 24, "cell_width": 10, "cell_height": 20});
    assert_eq!(core.requests(), [json!({"op": "attach", "session": "k3f9", "size": size})]);
}

#[test]
fn sends_keys_and_sizes_and_detaches() {
    // Ctrl-] as always, and as the kitty keyboard sends it.
    for detach in ["\x1d", "\x1b[93;5u"] {
        let (core, frames) = core_showing("\x1b[?1049hREADY");
        let mut terminal = Terminal::run(&core, &["attach", "fix login"]);
        terminal.wait_for("READY");
        assert!(terminal.is_raw());
        // Ctrl-C and a lone Escape are keys for the session.
        for keys in ["hé\r", "\x03", "\x1b"] {
            terminal.press(keys);
            assert_eq!(frames.recv_timeout(LIMIT).unwrap(), Frame::Input(keys.into()));
        }
        terminal.master.resize(PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 }).unwrap();
        // The kernel only sends it through the controlling terminal.
        terminal.signal(libc::SIGWINCH);
        let size = Size { cols: 100, rows: 30, cell_width: 0, cell_height: 0 };
        assert_eq!(frames.recv_timeout(LIMIT).unwrap(), Frame::Size(size));

        terminal.press(&format!("x{detach}y"));
        let (code, rest) = terminal.finish();
        assert_eq!(code, 0);
        assert_modes_off(&rest);
        assert!(rest.contains("\x1b[?1049l") && rest.contains("detached"), "{rest:?}");
        assert_eq!(frames.recv_timeout(LIMIT).unwrap(), Frame::Input("x".into()));
        assert_eq!(frames.recv_timeout(LIMIT).unwrap(), Frame::Exit(0), "nothing goes after the key");
        assert_eq!(core.requests().len(), 1, "detaching does not end the session");
    }
}

#[test]
fn a_signal_restores_the_terminal() {
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        let (core, _frames) = core_showing("READY");
        let mut terminal = Terminal::run(&core, &["attach", "k3f9"]);
        terminal.wait_for("READY");
        terminal.signal(signal);
        let (code, rest) = terminal.finish();
        assert_eq!(code, 128 + signal as u32);
        assert_modes_off(&rest);
    }
}

#[test]
fn a_lost_connection_is_an_error() {
    let core = Core::attaching(|mut stream| write(&mut stream, Frame::Screen("READY".into())));
    let mut terminal = Terminal::run(&core, &["attach", "k3f9"]);
    terminal.wait_for("READY");
    let (code, rest) = terminal.finish();
    assert_eq!(code, 1);
    assert_modes_off(&rest);
    assert!(rest.contains("bcode: lost the connection to the core"), "{rest:?}");
}

#[test]
fn a_refused_attach_does_not_touch_the_terminal() {
    let core = Core::answering(|request| match request {
        Request::Attach { .. } => Some(Reply::Error("the session ended".into())),
        _ => None,
    });
    let result = Terminal::run(&core, &["attach", "b2c4"]).finish();
    assert_eq!(result, (1, "bcode: the session ended\r\n".into()));
}

#[test]
fn a_session_does_not_attach_to_itself() {
    let core = Core::new();
    let env = [("BC_SESSION", "k3f9")];
    let result = Terminal::run_in(&core, Path::new("/"), &["attach", "k3f9"], &env).finish();
    assert_eq!(result, (1, "bcode: this terminal is session k3f9\r\n".into()));
}

#[test]
fn run_offers_to_create_the_project_and_attaches() {
    let repo = home();
    let path = repo.path().canonicalize().unwrap();
    let name = path.file_name().unwrap().to_str().unwrap();
    std::fs::create_dir_all(path.join(".git")).unwrap();
    std::fs::create_dir_all(path.join("src/deep")).unwrap();
    for (answer, created) in [("\r", true), ("n\r", false)] {
        let (core, _frames) = core_showing("READY");
        let mut terminal = Terminal::run_in(&core, &path.join("src/deep"), &["run"], &[]);
        terminal.wait_for(&format!("Create project \"{name}\" with {}? [Y/n] ", path.display()));
        terminal.press(answer);
        terminal.wait_for("n3w1\r\n");
        terminal.wait_for("READY");
        terminal.press("\x1d");
        assert_eq!(terminal.finish().0, 0);
        let requests = core.requests();
        let ops: Vec<_> = requests.iter().map(|r| r["op"].as_str().unwrap()).collect();
        if created {
            assert_eq!(ops, ["create_project", "start_session", "attach"]);
            assert_eq!(requests[0]["name"], name);
            assert_eq!(requests[0]["folders"], json!([{"path": path, "alias": null}]));
        } else {
            assert_eq!(ops, ["start_session", "attach"]);
        }
        let start = &requests[requests.len() - 2];
        assert_eq!(start["place"], json!({"directory": path.join("src/deep")}));
        assert_eq!(start["size"]["cols"], 80);
        assert_eq!(requests[requests.len() - 1]["session"], "n3w1");
    }
}

#[test]
fn detach_only_prints_the_id() {
    let core = Core::new();
    let result = Terminal::run(&core, &["resume", "b2c4", "--detach"]).finish();
    assert_eq!(result, (0, "n3w1\r\n".into()));
}

#[test]
fn forgetting_a_project_asks_first() {
    let core = Core::new();
    for (answer, requests) in [("\r", 0), ("n\r", 0), ("y\r", 1)] {
        let mut terminal = Terminal::run(&core, &["project", "rm", "shop"]);
        terminal.wait_for("[y/N] ");
        terminal.press(answer);
        assert_eq!(terminal.finish().0, 0);
        assert_eq!(core.requests().len(), requests);
    }
}

#[test]
fn ls_fits_the_terminal() {
    let core = Core::answering(|request| match request {
        Request::Snapshot => {
            let name = Some("a very long name ".repeat(20));
            let session = bc_proto::Session { name, ..crate::fake::session("k3f9") };
            Some(Reply::Snapshot(bc_proto::Snapshot { sessions: vec![session], ..Default::default() }))
        }
        _ => None,
    });
    let (code, output) = Terminal::run_in(&core, Path::new("/"), &["ls"], &[("NO_COLOR", "1")]).finish();
    assert_eq!(code, 0);
    assert_eq!(output.lines().count(), 2, "{output:?}");
    assert!(output.lines().all(|l| l.chars().count() <= 80) && output.contains('…'), "{output:?}");
}
