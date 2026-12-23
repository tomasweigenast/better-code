//! Paths as a tool of Claude Code names them.

use std::path::{Component, Path, PathBuf};

/// Absolute and without `.` or `..`. It does not look at links.
pub(crate) fn absolute(cwd: &Path, file: &str) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in cwd.join(file).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            _ => clean.push(part),
        }
    }
    clean
}
