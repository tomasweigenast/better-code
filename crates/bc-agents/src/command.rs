//! Stopping one command of a headless agent, and not the agent. The agent sees
//! its command fail and goes on.
//!
//! A command is found the way the Go version of better-code found it: the
//! processes that descend from the agent, and started since the tool call began.
//! Only one shell started by the agent in that window may be the command, and
//! only what descends from it is signaled. Everything is checked again, by pid
//! and start time, right before each signal, since pids are reused.

use std::collections::BTreeSet;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bc_proto::{Millis, now};

/// Start times are shown in whole seconds, and a tool call is logged a little
/// after its command starts: this much either way still counts as the command.
const SLACK: Millis = 2_000;
/// Between two looks at the process table while the command ends.
const POLL: Duration = Duration::from_millis(50);
const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "dash", "ksh", "fish"];

/// A process as it was seen: its pid, and its start time, which together do
/// not come back for another process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    pub pid: u32,
    started: String,
}

impl Ident {
    /// What the system says about the start of a process, as `ps` shows it.
    pub fn new(pid: u32, started: String) -> Self {
        Self { pid, started }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    /// This many processes were signaled, the command and what it started.
    Killed(usize),
    /// Nothing of it is left: it ended, or the agent did.
    Ended,
    /// This many commands of the agent started in the same window, so it is
    /// not known which one is this one. Nothing was signaled.
    Ambiguous(usize),
}

#[derive(Clone, Debug)]
struct Proc {
    ident: Ident,
    ppid: u32,
    zombie: bool,
    /// From the age that `ps` shows, so it is exact to the second.
    started_ms: Millis,
    comm: String,
}

/// The identity of a process, if it runs: what [`stop`] needs of the agent.
#[cfg(unix)]
pub fn identity(pid: u32) -> Option<Ident> {
    current(pid).map(|proc| proc.ident)
}

#[cfg(not(unix))]
pub fn identity(_pid: u32) -> Option<Ident> {
    None
}

/// Stops the command that the agent started at `since` (the time of its tool
/// call), and what that command started, but nothing else. `until` is when the
/// next tool call of the agent began, if it made one: its processes are not
/// this command's. The agent is left alone, and so are its other children.
#[cfg(unix)]
pub fn stop(agent: &Ident, since: Millis, until: Option<Millis>, grace: Duration) -> Result<Stopped> {
    if !may_signal(agent.pid) {
        bail!("process {} is not an agent", agent.pid);
    }
    let table = snapshot()?;
    if !table.iter().any(|proc| is(proc, agent)) {
        return Ok(Stopped::Ended);
    }
    let roots: Vec<&Proc> = table
        .iter()
        .filter(|proc| proc.ppid == agent.pid && !proc.zombie)
        .filter(|proc| proc.started_ms >= since - SLACK)
        .filter(|proc| until.is_none_or(|until| proc.started_ms < until - SLACK))
        .filter(|proc| is_shell(&proc.comm))
        .collect();
    let root = match roots.as_slice() {
        [] => return Ok(Stopped::Ended),
        [root] => root.ident.clone(),
        many => return Ok(Stopped::Ambiguous(many.len())),
    };
    let mut set = vec![root];
    grow(&table, &mut set, since);

    // Of the processes that were signaled: the count is of pids, once each.
    let mut hit = BTreeSet::new();
    for ident in &set {
        if signal(ident, libc::SIGTERM) {
            hit.insert(ident.pid);
        }
    }
    let deadline = Instant::now() + grace;
    loop {
        let table = snapshot()?;
        if !set.iter().any(|ident| table.iter().any(|proc| is(proc, ident))) || Instant::now() >= deadline {
            break;
        }
        thread::sleep(POLL);
    }
    // What the command started while it ended is its own too.
    let table = snapshot()?;
    grow(&table, &mut set, since);
    for ident in &set {
        if signal(ident, libc::SIGKILL) {
            hit.insert(ident.pid);
        }
    }
    Ok(if hit.is_empty() { Stopped::Ended } else { Stopped::Killed(hit.len()) })
}

#[cfg(not(unix))]
pub fn stop(_agent: &Ident, _since: Millis, _until: Option<Millis>, _grace: Duration) -> Result<Stopped> {
    bail!("stopping one command is not supported on this system")
}

/// Adds to `set` the processes that descend from its members, and started in
/// the window of the command. Those that are already there are left as they are.
#[cfg(unix)]
fn grow(table: &[Proc], set: &mut Vec<Ident>, since: Millis) {
    let mut next = 0;
    while next < set.len() {
        // Only from a member that is still the same process: a pid that is gone
        // may have been taken, and its children are not ours.
        let member = set[next].clone();
        if table.iter().any(|proc| is(proc, &member)) {
            for proc in table {
                let known = set.iter().any(|ident| ident.pid == proc.ident.pid);
                if proc.ppid == member.pid && !known && !proc.zombie && proc.started_ms >= since - SLACK {
                    set.push(proc.ident.clone());
                }
            }
        }
        next += 1;
    }
}

/// Whether `proc` is still the process that `ident` names, and not a zombie.
#[cfg(unix)]
fn is(proc: &Proc, ident: &Ident) -> bool {
    proc.ident == *ident && !proc.zombie
}

/// Sends a signal, if the process is still the one that `ident` names. The
/// check is made right before, since a pid may have been taken by another one.
#[cfg(unix)]
fn signal(ident: &Ident, sig: libc::c_int) -> bool {
    if !may_signal(ident.pid) {
        return false;
    }
    let Some(proc) = current(ident.pid) else { return false };
    if !is(&proc, ident) {
        return false;
    }
    // SAFETY: a plain system call, to a pid that was just checked.
    unsafe { libc::kill(ident.pid as libc::pid_t, sig) == 0 }
}

/// Never pid 0 or 1, and never better-code itself.
fn may_signal(pid: u32) -> bool {
    pid > 1 && pid != std::process::id()
}

fn is_shell(comm: &str) -> bool {
    let name = comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-');
    SHELLS.contains(&name)
}

#[cfg(unix)]
fn current(pid: u32) -> Option<Proc> {
    table_of(Some(pid)).ok()?.into_iter().find(|proc| proc.ident.pid == pid)
}

#[cfg(unix)]
fn snapshot() -> Result<Vec<Proc>> {
    table_of(None)
}

/// The process table, or one process of it. `ps` says nothing and fails when
/// the pid is not there: that is an empty table.
#[cfg(unix)]
fn table_of(pid: Option<u32>) -> Result<Vec<Proc>> {
    let mut command = Command::new("ps");
    command.args(["-o", "pid=,ppid=,stat=,etime=,lstart=,comm="]);
    match pid {
        Some(pid) => command.args(["-p", &pid.to_string()]),
        None => command.arg("-A"),
    };
    let output = command.output()?;
    let at = now();
    Ok(String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| parse(line, at)).collect())
}

/// One line of `ps`: pid, ppid, stat, etime, the five words of lstart, comm.
fn parse(line: &str, at: Millis) -> Option<Proc> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 10 {
        return None;
    }
    let pid = fields[0].parse().ok()?;
    let ppid = fields[1].parse().ok()?;
    let age = etime(fields[3])?;
    Some(Proc {
        ident: Ident { pid, started: fields[4..9].join(" ") },
        ppid,
        zombie: fields[2].starts_with('Z'),
        started_ms: at - age * 1000,
        comm: fields[9..].join(" "),
    })
}

/// The elapsed time that `ps` shows, `[[dd-]hh:]mm:ss`, in seconds.
fn etime(text: &str) -> Option<Millis> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<Millis>().ok()?, rest),
        None => (0, text),
    };
    let parts: Vec<Millis> = rest.split(':').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let seconds = parts.iter().fold(0, |acc, part| acc * 60 + part);
    Some(days * 86_400 + seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_lines() {
        let proc =
            parse("  412   1 Ss   01-02:03:04 Sat Dec 26 10:00:00 2026 /bin/zsh -c x", 1_000_000).unwrap();
        assert_eq!(proc.ident, Ident::new(412, "Sat Dec 26 10:00:00 2026".into()));
        assert_eq!((proc.ppid, proc.zombie), (1, false));
        assert_eq!(proc.started_ms, 1_000_000 - (93_784 * 1000));
        assert_eq!(proc.comm, "/bin/zsh -c x");
        assert!(parse("garbage", 0).is_none());
    }

    #[test]
    fn elapsed_times() {
        assert_eq!(etime("00:05"), Some(5));
        assert_eq!(etime("01:02:03"), Some(3_723));
        assert_eq!(etime("2-00:00:01"), Some(172_801));
        assert_eq!(etime("x"), None);
    }

    #[test]
    fn only_shells_can_be_a_command() {
        assert!(is_shell("/bin/zsh"));
        assert!(is_shell("-bash"));
        assert!(!is_shell("node"));
        assert!(!is_shell("sleep"));
    }

    #[test]
    fn never_the_agent_nor_the_system() {
        assert!(!may_signal(0));
        assert!(!may_signal(1));
        assert!(!may_signal(std::process::id()));
        assert!(may_signal(std::process::id() + 1));
    }
}

/// Tests start their own processes, and only signal those, by the identity
/// that `ps` gives them right after they start.
#[cfg(all(test, unix))]
mod process_tests {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Stdio};
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    /// A fake agent: a shell that runs what is written to its standard input,
    /// as Claude Code's Bash tool makes its commands children of the agent.
    /// Each background job prints its pid.
    struct Agent {
        child: Child,
        input: ChildStdin,
        pids: Receiver<u32>,
        /// Everything that was started, to be killed at the end of the test.
        started: Vec<Ident>,
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            for ident in &self.started {
                signal(ident, libc::SIGKILL);
            }
            signal(&identity(self.child.id()).unwrap_or(Ident::new(0, String::new())), libc::SIGKILL);
            let _ = self.child.wait();
        }
    }

    impl Agent {
        fn start() -> Self {
            let mut child = Command::new("sh")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("sh");
            let input = child.stdin.take().expect("stdin");
            let stdout = child.stdout.take().expect("stdout");
            let (sender, pids) = channel();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Ok(pid) = line.trim().parse() {
                        let _ = sender.send(pid);
                    }
                }
            });
            Self { child, input, pids, started: vec![] }
        }

        fn ident(&self) -> Ident {
            identity(self.child.id()).expect("the agent runs")
        }

        /// Runs `line` in the background and returns the pid of the job.
        fn run(&mut self, line: &str) -> u32 {
            writeln!(self.input, "{line} & echo $!").expect("write");
            let pid = self.pids.recv_timeout(Duration::from_secs(5)).expect("a pid");
            self.started.push(identity(pid).expect("the job runs"));
            pid
        }

        fn alive(pid: u32) -> bool {
            current(pid).is_some_and(|proc| !proc.zombie)
        }
    }

    /// Older than the slack, so that what the agent started before the call is
    /// not taken for the command.
    fn pass_time() -> Millis {
        thread::sleep(Duration::from_millis(3_500));
        now()
    }

    fn settle() {
        thread::sleep(Duration::from_millis(300));
    }

    #[test]
    fn stops_the_command_and_what_it_started_but_not_the_agent_or_its_other_children() {
        let mut agent = Agent::start();
        let server = agent.run("sleep 300");
        let older_shell = agent.run("sh -c 'sleep 300; true'");
        let since = pass_time();
        let command = agent.run("sh -c 'sleep 300 & sleep 300'");
        settle();
        let descendants: Vec<u32> =
            snapshot().unwrap().into_iter().filter(|p| p.ppid == command).map(|p| p.ident.pid).collect();
        assert_eq!(descendants.len(), 2, "the command started two sleeps");

        let stopped = stop(&agent.ident(), since, None, Duration::from_secs(2)).unwrap();
        assert_eq!(stopped, Stopped::Killed(1 + descendants.len()));
        settle();
        assert!(!Agent::alive(command));
        assert!(descendants.iter().all(|pid| !Agent::alive(*pid)));
        assert!(Agent::alive(server), "a server that was started before the call survives");
        assert!(Agent::alive(older_shell), "another shell of the agent survives");
        assert!(Agent::alive(agent.child.id()), "the agent goes on");
    }

    #[test]
    fn a_command_that_ignores_sigterm_is_killed() {
        let mut agent = Agent::start();
        let since = pass_time();
        let command = agent.run("sh -c \"trap '' TERM; sleep 300\"");
        settle();
        let stopped = stop(&agent.ident(), since, None, Duration::from_millis(300)).unwrap();
        assert!(matches!(stopped, Stopped::Killed(n) if n >= 1), "{stopped:?}");
        settle();
        assert!(!Agent::alive(command));
    }

    #[test]
    fn a_child_in_another_process_group_is_killed_too() {
        let mut agent = Agent::start();
        let since = pass_time();
        let command = agent.run("sh -c 'set -m; sleep 300 & wait'");
        settle();
        // Its own process group: it is not in the group of the command.
        let grandchildren: Vec<u32> =
            snapshot().unwrap().into_iter().filter(|p| p.ppid == command).map(|p| p.ident.pid).collect();
        assert_eq!(grandchildren.len(), 1);
        let stopped = stop(&agent.ident(), since, None, Duration::from_secs(2)).unwrap();
        assert!(matches!(stopped, Stopped::Killed(n) if n >= 2), "{stopped:?}");
        settle();
        assert!(!Agent::alive(command) && !Agent::alive(grandchildren[0]));
    }

    #[test]
    fn a_command_that_ended_is_said_so() {
        let mut agent = Agent::start();
        let since = pass_time();
        agent.run("sh -c 'sleep 0.1'");
        thread::sleep(Duration::from_millis(600));
        assert_eq!(stop(&agent.ident(), since, None, Duration::from_secs(1)).unwrap(), Stopped::Ended);
    }

    #[test]
    fn two_commands_at_once_are_refused_and_none_is_signaled() {
        let mut agent = Agent::start();
        let since = pass_time();
        let first = agent.run("sh -c 'sleep 300; true'");
        let second = agent.run("sh -c 'sleep 300; true'");
        settle();
        let stopped = stop(&agent.ident(), since, None, Duration::from_secs(1)).unwrap();
        assert_eq!(stopped, Stopped::Ambiguous(2));
        assert!(Agent::alive(first) && Agent::alive(second));
    }

    #[test]
    fn a_command_that_started_after_the_next_tool_call_is_not_this_one() {
        let mut agent = Agent::start();
        let since = pass_time();
        let next_call = now();
        thread::sleep(Duration::from_millis(2_500));
        let later = agent.run("sh -c 'sleep 300; true'");
        settle();
        // The agent made a call after this one: what started after it is not this.
        assert_eq!(
            stop(&agent.ident(), since, Some(next_call), Duration::from_secs(1)).unwrap(),
            Stopped::Ended
        );
        assert!(Agent::alive(later));
    }

    #[test]
    fn an_agent_that_is_gone_or_another_pid_is_not_signaled() {
        let mut agent = Agent::start();
        let since = pass_time();
        let command = agent.run("sh -c 'sleep 300; true'");
        settle();
        let wrong = Ident::new(agent.child.id(), "Mon Jan  1 00:00:00 1990".into());
        assert_eq!(stop(&wrong, since, None, Duration::from_secs(1)).unwrap(), Stopped::Ended);
        assert!(Agent::alive(command), "the identity must match before anything is signaled");
        assert!(stop(&Ident::new(1, String::new()), since, None, Duration::from_secs(1)).is_err());
    }

    #[test]
    fn a_pid_taken_by_another_process_is_not_signaled() {
        let mut agent = Agent::start();
        let command = agent.run("sh -c 'sleep 300; true'");
        settle();
        let other = Ident::new(command, "Mon Jan  1 00:00:00 1990".into());
        assert!(!signal(&other, libc::SIGKILL));
        assert!(Agent::alive(command));
    }
}
