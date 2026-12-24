//! Claims the folder of the data. The folder of the previous version moves to
//! `~/.bc` once, when the core starts without `BC_HOME`.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bc_proto::{HOME_DIR, MOVE_FAILED_FILE, PREVIOUS_HOME_DIR, UnixStream, home_in};

/// The folder of the core, with its lock held until the core ends.
pub struct Claim {
    pub home: PathBuf,
    pub lock: File,
    /// What happened to the previous folder, for the log.
    pub note: Option<String>,
}

/// Locks the folder of the core and moves the previous one if it must. None
/// when a core that answers is running. `fixed` is `BC_HOME`: no move then.
///
/// A core that loses the race for the previous folder finds it gone and starts
/// over from [`home_in`]. The folder is never created again once moved.
pub fn claim(user: &Path, fixed: Option<&Path>) -> Result<Option<Claim>> {
    let end = Instant::now() + Duration::from_secs(30);
    'folder: loop {
        let home = fixed.map_or_else(|| home_in(user), Path::to_path_buf);
        ensure!(
            !home.is_file(),
            "{} is a file, but better-code keeps its data in a folder with that name; move the file away and start again",
            home.display()
        );
        let moving = fixed.is_none() && home == user.join(PREVIOUS_HOME_DIR);
        if !moving {
            std::fs::create_dir_all(&home).with_context(|| format!("creating {}", home.display()))?;
        }
        let lock_path = home.join("core.lock");
        let lock =
            match OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path) {
                Ok(lock) => lock,
                // The folder was moved meanwhile: the next pass finds the new one.
                Err(e) if moving && e.kind() == std::io::ErrorKind::NotFound => continue 'folder,
                Err(e) => return Err(e).context("creating core.lock"),
            };
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::Error(e)) => return Err(e).context("locking core.lock"),
                Err(TryLockError::WouldBlock) => {
                    // It removes its socket first, and then its sessions take a while.
                    if UnixStream::connect(home.join("core.sock")).is_ok() {
                        return Ok(None);
                    }
                    if !same_file(&lock_path, &lock) {
                        continue 'folder;
                    }
                    ensure!(Instant::now() < end, "another core is running but does not answer");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        if !same_file(&lock_path, &lock) {
            continue 'folder;
        }
        if !moving {
            return Ok(Some(Claim { home, lock, note: None }));
        }
        let (home, note) = move_previous(&home, &user.join(HOME_DIR));
        return Ok(Some(Claim { home, lock, note: Some(note) }));
    }
}

/// Renames the previous folder to `current`, unless something keeps it there.
/// Returns the folder that is used now, and what happened.
fn move_previous(previous: &Path, current: &Path) -> (PathBuf, String) {
    if current.exists() {
        return (
            previous.to_path_buf(),
            format!("{} already exists; the data stays in {}", current.display(), previous.display()),
        );
    }
    let worktrees = previous.join("worktrees");
    if worktrees.read_dir().is_ok_and(|mut dir| dir.next().is_some()) {
        let note = format!("plans have worktrees in {}; the data stays there", previous.display());
        return (previous.to_path_buf(), note);
    }
    match std::fs::rename(previous, current) {
        Ok(()) => (current.to_path_buf(), format!("moved {} to {}", previous.display(), current.display())),
        Err(e) => {
            let note = format!(
                "moving {} to {} failed, so it stays there: {e}",
                previous.display(),
                current.display()
            );
            let _ = std::fs::write(previous.join(MOVE_FAILED_FILE), format!("{e}\n"));
            (previous.to_path_buf(), note)
        }
    }
}

#[cfg(unix)]
fn same_file(path: &Path, file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(path), file.metadata()) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(path: &Path, _file: &File) -> bool {
    path.exists()
}

#[cfg(all(test, unix))]
mod tests {
    use bc_proto::UnixListener;

    use super::*;

    /// A fake home directory with the previous folder in it.
    fn user() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("bc").tempdir_in("/tmp").unwrap()
    }

    #[test]
    fn the_folder_is_bc_unless_only_the_previous_one_exists() {
        let user = user();
        let (current, previous) = (user.path().join(HOME_DIR), user.path().join(PREVIOUS_HOME_DIR));
        assert_eq!(home_in(user.path()), current, "a new user gets ~/.bc");
        std::fs::create_dir(&previous).unwrap();
        assert_eq!(home_in(user.path()), previous, "until the core moves it");
        std::fs::create_dir(&current).unwrap();
        assert_eq!(home_in(user.path()), current, "~/.bc wins once it exists");
    }

    #[test]
    fn the_previous_folder_moves_once_and_keeps_its_lock() {
        let user = user();
        let previous = user.path().join(PREVIOUS_HOME_DIR);
        std::fs::create_dir_all(previous.join("worktrees")).unwrap();
        std::fs::write(previous.join("bc.db"), "data").unwrap();
        let claim = claim(user.path(), None).unwrap().unwrap();
        assert_eq!(claim.home, user.path().join(HOME_DIR));
        assert!(!previous.exists(), "moved, and not created again");
        assert_eq!(std::fs::read_to_string(claim.home.join("bc.db")).unwrap(), "data");
        let inside = File::open(claim.home.join("core.lock")).unwrap();
        assert!(inside.try_lock().is_err(), "the lock went with the folder");
        drop(claim);
        // Now the new folder is the only one: nothing moves again.
        let again = super::claim(user.path(), None).unwrap().unwrap();
        assert!(again.note.is_none());
    }

    #[test]
    fn worktrees_keep_the_previous_folder() {
        let user = user();
        let previous = user.path().join(PREVIOUS_HOME_DIR);
        std::fs::create_dir_all(previous.join("worktrees/plan-1")).unwrap();
        let claim = claim(user.path(), None).unwrap().unwrap();
        assert_eq!(claim.home, previous);
        assert!(claim.note.unwrap().contains("worktrees"));
        assert!(!user.path().join(HOME_DIR).exists());
    }

    #[test]
    fn an_empty_worktrees_folder_does_not_stop_the_move() {
        let user = user();
        std::fs::create_dir_all(user.path().join(PREVIOUS_HOME_DIR).join("worktrees")).unwrap();
        let claim = claim(user.path(), None).unwrap().unwrap();
        assert_eq!(claim.home, user.path().join(HOME_DIR));
    }

    #[test]
    fn both_folders_keep_the_current_one() {
        let user = user();
        std::fs::create_dir_all(user.path().join(PREVIOUS_HOME_DIR)).unwrap();
        std::fs::create_dir_all(user.path().join(HOME_DIR)).unwrap();
        let claim = claim(user.path(), None).unwrap().unwrap();
        assert_eq!(claim.home, user.path().join(HOME_DIR));
        assert!(user.path().join(PREVIOUS_HOME_DIR).is_dir());
    }

    #[test]
    fn a_file_named_like_the_folder_is_refused_and_kept() {
        let user = user();
        std::fs::write(user.path().join(HOME_DIR), "BC_ENV_ARGS=1").unwrap();
        let err = claim(user.path(), None).err().unwrap().to_string();
        assert!(err.contains("is a file"), "{err}");
        assert_eq!(std::fs::read_to_string(user.path().join(HOME_DIR)).unwrap(), "BC_ENV_ARGS=1");
    }

    #[test]
    fn a_running_core_in_the_previous_folder_is_not_moved() {
        let user = user();
        let previous = user.path().join(PREVIOUS_HOME_DIR);
        std::fs::create_dir_all(&previous).unwrap();
        let first = claim(user.path(), Some(&previous)).unwrap().unwrap();
        // The core answers on its socket, so the one that starts now leaves.
        let listener = UnixListener::bind(previous.join("core.sock")).unwrap();
        assert!(super::claim(user.path(), None).unwrap().is_none());
        assert!(previous.is_dir());
        assert!(!user.path().join(HOME_DIR).exists());
        // As a core that ends: the socket goes first, then the lock.
        std::fs::remove_file(previous.join("core.sock")).unwrap();
        drop(listener);
        drop(first);
        assert!(super::claim(user.path(), None).unwrap().is_some());
    }

    #[test]
    fn a_failed_move_says_why_and_stays() {
        let user = user();
        let previous = user.path().join(PREVIOUS_HOME_DIR);
        std::fs::create_dir_all(&previous).unwrap();
        // A parent that does not exist makes the rename fail.
        let (home, note) = move_previous(&previous, &user.path().join("missing/bc"));
        assert_eq!(home, previous);
        assert!(note.contains("failed"), "{note}");
        assert!(bc_proto::notice_in(user.path()).is_some_and(|n| n.contains("failed")));
    }

    #[test]
    fn the_notice_says_nothing_when_there_is_nothing_to_say() {
        let user = user();
        assert_eq!(bc_proto::notice_in(user.path()), None);
        std::fs::create_dir_all(user.path().join(PREVIOUS_HOME_DIR)).unwrap();
        assert_eq!(bc_proto::notice_in(user.path()), None, "moves on the next start");
        std::fs::create_dir_all(user.path().join(HOME_DIR)).unwrap();
        assert!(bc_proto::notice_in(user.path()).unwrap().contains("left behind"));
    }

    #[test]
    fn two_cores_at_once_leave_one_folder() {
        let user = user();
        std::fs::create_dir_all(user.path().join(PREVIOUS_HOME_DIR)).unwrap();
        let path = user.path().to_path_buf();
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || claim(&path, None).unwrap().map(|c| c.home))
            })
            .collect();
        let homes: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        // The one that lost gets nothing: the lock was held when it looked.
        assert!(homes.iter().flatten().all(|h| h == &user.path().join(HOME_DIR)), "{homes:?}");
        assert!(!user.path().join(PREVIOUS_HOME_DIR).exists());
    }
}
