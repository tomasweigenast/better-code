//! The environment of sessions, and of this process.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use crate::log;

const MARK: &str = "__bc_env__";

/// The environment that the user's shell sets up in a terminal. Empty, which
/// means our own, if the shell fails or hangs.
pub fn login_env(shell: &str) -> Vec<(String, String)> {
    let script = format!("printf {MARK}; env -0; printf {MARK}");
    let mut command = Command::new(shell);
    command.args(["-l", "-i", "-c", &script]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    // SAFETY: setsid is safe to call between fork and exec.
    unsafe {
        // An interactive shell takes over the terminal, if we have one.
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            log!("login shell {shell}: {e}");
            return vec![];
        }
    };
    let mut stdout = child.stdout.take().expect("piped");
    let (tx, rx) = channel();
    thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    let env = parse(&String::from_utf8_lossy(&out));
    if env.is_empty() {
        log!("login shell {shell}: no environment, using our own");
    }
    env
}

/// What is between the marks: startup files may print anything around it.
fn parse(out: &str) -> Vec<(String, String)> {
    let Some(vars) = out.split(MARK).nth(1) else { return vec![] };
    vars.split('\0')
        .filter_map(|v| v.split_once('='))
        // Of that shell, not of the user.
        .filter(|(name, _)| !matches!(*name, "_" | "SHLVL" | "PWD" | "OLDPWD"))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// The core may be started from a session or by an agent. What it runs must not
/// pass for them.
pub fn forget_who_started_us() {
    for name in ["BC_SESSION", "BC_RUN", "BC_AGENT_ID", "BC_AGENT", "BC_ROLE", "BC_DELEGATED"] {
        // SAFETY: called before there are other threads.
        unsafe { std::env::remove_var(name) };
    }
}

/// The same environment with a directory before the others in the PATH.
pub fn with_path(env: &[(String, String)], dir: &Path) -> Vec<(String, String)> {
    let mut env = env.to_vec();
    let path = env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone());
    let path = path.or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
    let dirs = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&path));
    if let Ok(path) = std::env::join_paths(dirs) {
        env.retain(|(k, _)| k != "PATH");
        env.push(("PATH".into(), path.to_string_lossy().into_owned()));
    }
    env
}

pub fn prepare_process() {
    #[cfg(unix)]
    // SAFETY: plain system calls with valid arguments.
    unsafe {
        // Outlives the terminal it was started from.
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
        // Apps get 256 files, few for many terminals and connections.
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            limit.rlim_cur = limit.rlim_cur.max(limit.rlim_max.min(10_240));
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_what_is_between_the_marks() {
        let out = format!("Welcome!\nX=1\0{MARK}PATH=/a:/b\0MULTI=a\nb=c\0SHLVL=2\0EMPTY=\0{MARK}bye=1\0");
        let want = [("PATH", "/a:/b"), ("MULTI", "a\nb=c"), ("EMPTY", "")];
        assert_eq!(parse(&out), want.map(|(k, v)| (k.to_owned(), v.to_owned())));
        assert_eq!(parse("command not found"), []);
    }

    #[test]
    fn our_directory_goes_first() {
        let env = [("A".into(), "1".into()), ("PATH".into(), "/a".into())];
        let path = std::env::join_paths(["/our bc", "/a"]).unwrap().into_string().unwrap();
        let want = [("A".to_owned(), "1".to_owned()), ("PATH".to_owned(), path)];
        assert_eq!(with_path(&env, Path::new("/our bc")), want);
        // Without one, ours.
        assert!(with_path(&[], Path::new("/our bc"))[0].1.contains("/bin"));
    }

    #[test]
    #[cfg(unix)]
    fn asks_the_shell() {
        assert!(login_env("/bin/sh").iter().any(|(k, _)| k == "PATH"));
        assert_eq!(login_env("/no/such/shell"), []);
        assert_eq!(login_env("/usr/bin/false"), []);
    }
}
