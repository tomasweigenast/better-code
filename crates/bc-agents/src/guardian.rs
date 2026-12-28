//! A process that outlives ours for a moment, to end the agents if we are
//! killed: they would go on changing files, next to whoever takes their place.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::process::{ChildStdin, Command, Stdio};

use anyhow::{Context, Result};
use parking_lot::Mutex;

use crate::command::Tree;

/// Its input, which closes with us.
static GUARDIAN: Mutex<Option<ChildStdin>> = Mutex::new(None);

/// Starts it. `command` has to call [`guard`] with its input.
pub fn start_guardian(command: &mut Command) -> Result<()> {
    #[cfg(unix)]
    // Whatever ends our group must not end it.
    std::os::unix::process::CommandExt::process_group(command, 0);
    command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = command.spawn().context("starting the guardian")?;
    *GUARDIAN.lock() = child.stdin.take();
    Ok(())
}

/// An agent started, with a group of its own.
pub(crate) fn started(pid: u32) {
    tell('+', pid);
}

/// It ended. To be called while the pid cannot be of somebody else.
pub(crate) fn ended(pid: u32) {
    tell('-', pid);
}

fn tell(what: char, pid: u32) {
    let mut guardian = GUARDIAN.lock();
    // Without a guardian agents work as well.
    if guardian.as_mut().is_some_and(|input| writeln!(input, "{what}{pid}").is_err()) {
        *guardian = None;
    }
}

/// What the guardian does until its input ends.
pub fn guard(input: impl BufRead) {
    let left = left(input);
    // Listing what descends from them takes a while, and nobody reads them any
    // more: they are frozen first, so that they do nothing meanwhile.
    #[cfg(unix)]
    for pid in &left {
        // SAFETY: a plain system call, on the group of an agent that nobody
        // waited for.
        unsafe { libc::killpg(*pid, libc::SIGSTOP) };
    }
    for pid in left {
        // Before its group: what left it is found through its parent. If it
        // fails, the group is still ended.
        let _ = Tree::of(pid.unsigned_abs()).kill(&mut BTreeSet::new());
        #[cfg(unix)]
        // SAFETY: a plain system call. The group is of an agent that nobody
        // waited for, or its pid would have been taken out.
        unsafe {
            libc::killpg(pid, libc::SIGKILL)
        };
        #[cfg(not(unix))]
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).status();
    }
}

/// The agents that did not end.
fn left(input: impl BufRead) -> BTreeSet<i32> {
    let mut left = BTreeSet::new();
    for line in input.lines().map_while(Result::ok) {
        // 0 and 1 would be everybody.
        let pid = |text: &str| text.parse().ok().filter(|pid| *pid > 1);
        if let Some(pid) = line.strip_prefix('+').and_then(pid) {
            left.insert(pid);
        } else if let Some(pid) = line.strip_prefix('-').and_then(pid) {
            left.remove(&pid);
        }
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_who_did_not_end() {
        let input = "+12\n+13\n-12\n+0\n+1\n+-5\nx\n+14\n";
        assert_eq!(left(input.as_bytes()), BTreeSet::from([13, 14]));
    }

    #[cfg(unix)]
    #[test]
    fn ends_the_group_of_an_agent() {
        let mut command = Command::new("sh");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.args(["-c", "sleep 60 & wait"]).spawn().unwrap();
        guard(format!("+{}\n", child.id()).as_bytes());
        assert!(!child.wait().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn ends_what_left_the_group_of_an_agent() {
        use std::io::BufReader;
        use std::time::{Duration, Instant};

        let mut command = Command::new("sh");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.args(["-c", "set -m; sleep 300 & echo $!; wait"]).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let job = line.trim().parse().unwrap();
        let identity = crate::command::identity(job).expect("the job runs");
        guard(format!("+{}\n", child.id()).as_bytes());
        assert!(!child.wait().unwrap().success());
        let until = Instant::now() + Duration::from_secs(5);
        while crate::command::identity(job).as_ref() == Some(&identity) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(crate::command::identity(job), Some(identity));
    }
}
