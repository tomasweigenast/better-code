//! `core.log`: for diagnosing what the database cannot tell.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 5 << 20;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

/// Without this, for instance in tests, the log goes to stderr.
pub fn to_file(path: &Path) {
    if path.metadata().is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = LOG.set(Mutex::new(file));
        std::panic::set_hook(Box::new(|info| write(format_args!("panic: {info}"))));
    }
}

pub fn write(message: std::fmt::Arguments) {
    match LOG.get() {
        Some(file) => {
            let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
            let _ = writeln!(file, "{} {message}", bc_proto::now());
        }
        None => eprintln!("{message}"),
    }
}

#[macro_export]
#[doc(hidden)]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log::write(format_args!($($arg)*)) };
}
