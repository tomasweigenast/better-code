//! What a terminal view shows and types into.

use anyhow::Result;
use async_channel::Sender;
use bc_client::RemoteTerminal;
use bc_term::{Emulator, Event, GridSize, Palette};
use parking_lot::{MappedMutexGuard, Mutex, MutexGuard};

const SCROLLBACK: usize = 10_000;

pub enum ScreenEvent {
    Terminal(Event),
    /// The connection to the core ended.
    Lost,
}

pub enum Screen {
    /// Nothing yet: an empty screen without a process.
    Blank(Box<Mutex<Emulator>>),
    Remote(RemoteTerminal),
    #[cfg(feature = "driver")]
    Local(bc_term::Terminal),
    /// Keeps what is typed.
    #[cfg(test)]
    Fake(Box<Mutex<Emulator>>, std::sync::Arc<Mutex<Vec<u8>>>),
}

impl Screen {
    pub fn blank() -> Self {
        let mut emulator = Emulator::new(GridSize::new(80, 24), Palette::DARK, 0);
        // No cursor.
        emulator.feed(b"\x1b[?25l");
        Self::Blank(Box::new(Mutex::new(emulator)))
    }

    /// Attaches to a session of the core. Blocks.
    pub fn remote(session: &str, size: GridSize, events: Sender<ScreenEvent>) -> Result<Self> {
        let lost = events.clone();
        let terminal = RemoteTerminal::attach(
            session,
            size,
            Palette::DARK,
            SCROLLBACK,
            move |event| drop(events.try_send(ScreenEvent::Terminal(event))),
            move || drop(lost.try_send(ScreenEvent::Lost)),
        )?;
        Ok(Self::Remote(terminal))
    }

    /// Runs a command here instead of in the core.
    #[cfg(feature = "driver")]
    pub fn local(command: Vec<String>, size: GridSize, events: Sender<ScreenEvent>) -> Result<Self> {
        let spawn = bc_term::Spawn {
            command,
            cwd: "/".into(),
            env: vec![],
            size,
            palette: Palette::DARK,
            scrollback: SCROLLBACK,
        };
        let sink = move |event| drop(events.try_send(ScreenEvent::Terminal(event)));
        Ok(Self::Local(bc_term::Terminal::spawn(spawn, sink)?))
    }

    /// What programs must know about it, the core tells them.
    pub fn set_palette(&self, palette: &Palette) {
        #[cfg(feature = "driver")]
        if let Self::Local(terminal) = self {
            return terminal.set_palette(palette.clone());
        }
        let mut emulator = self.lock();
        if emulator.palette() != palette {
            emulator.set_palette(palette.clone());
        }
    }

    pub fn is_blank(&self) -> bool {
        matches!(self, Self::Blank(_))
    }

    pub fn lock(&self) -> MappedMutexGuard<'_, Emulator> {
        match self {
            Self::Blank(emulator) => MutexGuard::map(emulator.lock(), |e| e),
            Self::Remote(terminal) => MutexGuard::map(terminal.lock(), |e| e),
            #[cfg(feature = "driver")]
            Self::Local(terminal) => terminal.lock(),
            #[cfg(test)]
            Self::Fake(emulator, _) => MutexGuard::map(emulator.lock(), |e| e),
        }
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        match self {
            Self::Blank(_) => {}
            Self::Remote(terminal) => terminal.write(bytes),
            #[cfg(feature = "driver")]
            Self::Local(terminal) => terminal.write(bytes),
            #[cfg(test)]
            Self::Fake(_, typed) => typed.lock().extend(bytes.into()),
        }
    }

    pub fn resize(&self, size: GridSize) {
        match self {
            Self::Blank(emulator) => emulator.lock().resize(size),
            Self::Remote(terminal) => terminal.resize(size),
            #[cfg(feature = "driver")]
            Self::Local(terminal) => terminal.resize(size),
            #[cfg(test)]
            Self::Fake(emulator, _) => emulator.lock().resize(size),
        }
    }
}
