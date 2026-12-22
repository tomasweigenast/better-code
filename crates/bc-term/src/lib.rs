//! Terminal emulation and PTY processes, independent of any UI.
//!
//! [`Emulator`] turns PTY output into a [`Frame`] a UI can paint, and user
//! input into bytes for the PTY. [`Terminal`] runs a process on a PTY and
//! feeds an emulator from its own threads.

mod blocks;
mod dump;
mod emulator;
mod frame;
mod keys;
mod mouse;
mod palette;
mod terminal;

pub use blocks::{Block, block};
pub use emulator::{Effect, Emulator, GridSize, SelectKind};
pub use frame::{Cursor, CursorShape, Fill, Frame, Row, TextRun, Underline};
pub use keys::{Mods, encode_key};
pub use mouse::{MouseAction, MouseButton};
pub use palette::{Palette, Rgb};
pub use terminal::{Event, Output, Spawn, Stopper, Terminal, Watcher};
