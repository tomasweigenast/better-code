use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread;

use anyhow::{Result, bail};
use bc_proto::{Frame, Reply, Request, Size};
use bc_term::{Effect, Emulator, Event, GridSize, Palette};
use parking_lot::{Mutex, MutexGuard};

use crate::Client;

/// A session's terminal, seen from a client. The core owns the process and
/// answers its queries; this keeps a copy of the screen. Same interface as
/// [`bc_term::Terminal`], except that dropping it only detaches.
pub struct RemoteTerminal {
    emulator: Arc<Mutex<Emulator>>,
    awake: Arc<AtomicBool>,
    output: Sender<Frame>,
    requested: Mutex<GridSize>,
}

fn to_size(s: GridSize) -> Size {
    Size { cols: s.cols, rows: s.rows, cell_width: s.cell_width, cell_height: s.cell_height }
}

fn to_grid(s: Size) -> GridSize {
    GridSize { cols: s.cols, rows: s.rows, cell_width: s.cell_width, cell_height: s.cell_height }
}

impl RemoteTerminal {
    /// Attaches to a session. Blocks until the core answers; `sink` is called
    /// from a background thread. [`Event::Exit`] is the last event, unless the
    /// connection to the core is lost: then `on_lost` is called instead.
    pub fn attach(
        session: &str,
        size: GridSize,
        palette: Palette,
        scrollback: usize,
        sink: impl Fn(Event) + Send + 'static,
        on_lost: impl FnOnce() + Send + 'static,
    ) -> Result<Self> {
        let mut client = Client::connect_or_start()?;
        let Reply::Ok = client.request(&Request::Attach { session: session.into(), size: to_size(size) })?
        else {
            bail!("unexpected reply");
        };
        let mut reader = client.into_stream();
        let mut writer = reader.try_clone()?;
        let emulator = Arc::new(Mutex::new(Emulator::new(size, palette, scrollback)));
        let awake = Arc::new(AtomicBool::new(false));

        let (output, frames) = channel::<Frame>();
        thread::Builder::new().name("attach-write".into()).spawn(move || {
            for frame in frames {
                if frame.write(&mut writer).is_err() {
                    break;
                }
            }
            // Detached: this also ends the reader.
            let _ = writer.shutdown(std::net::Shutdown::Both);
        })?;

        let (screen, flag) = (emulator.clone(), awake.clone());
        thread::Builder::new().name("attach-read".into()).spawn(move || {
            loop {
                let mut emulator;
                let effects = match Frame::read(&mut reader) {
                    Ok(Some(Frame::Output(bytes))) => {
                        emulator = screen.lock();
                        emulator.feed(&bytes)
                    }
                    Ok(Some(Frame::Screen(bytes))) => {
                        emulator = screen.lock();
                        *emulator = Emulator::new(emulator.size(), emulator.palette().clone(), scrollback);
                        emulator.feed(&bytes);
                        vec![]
                    }
                    Ok(Some(Frame::Size(size))) => {
                        emulator = screen.lock();
                        emulator.resize(to_grid(size));
                        vec![]
                    }
                    Ok(Some(Frame::Exit(code))) => return sink(Event::Exit(code)),
                    Ok(Some(Frame::Message(_) | Frame::Input(_))) => continue,
                    Ok(None) | Err(_) => return on_lost(),
                };
                MutexGuard::unlock_fair(emulator);
                for effect in effects {
                    match effect {
                        Effect::Reply(_) => {}
                        Effect::Title(title) => sink(Event::Title(title)),
                        Effect::Copy(text) => sink(Event::Copy(text)),
                        Effect::Bell => sink(Event::Bell),
                    }
                }
                if !flag.swap(true, Ordering::AcqRel) {
                    sink(Event::Wake);
                }
            }
        })?;
        Ok(Self { emulator, awake, output, requested: Mutex::new(size) })
    }

    /// The screen. Locking it allows the next [`Event::Wake`].
    pub fn lock(&self) -> MutexGuard<'_, Emulator> {
        self.awake.store(false, Ordering::Release);
        self.emulator.lock()
    }

    /// Queues input for the process; never blocks.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            let _ = self.output.send(Frame::Input(bytes));
        }
    }

    /// Asks for a size. The screen changes when the core says so, in step with
    /// the output for it.
    pub fn resize(&self, size: GridSize) {
        let mut requested = self.requested.lock();
        if size.cols > 0 && size.rows > 0 && *requested != size {
            *requested = size;
            let _ = self.output.send(Frame::Size(to_size(size)));
        }
    }
}
