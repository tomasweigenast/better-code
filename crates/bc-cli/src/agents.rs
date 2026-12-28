//! Giving work to headless agents, and following them.

use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_agents::plain;
use bc_client::{Client, Refused, Update};
use bc_proto::{
    Agent, AgentChoice, AgentStatus, AgentUpdate, BackgroundCommand, Change, Delegated, Entry, Millis, Reply,
    Request, Snapshot, StartAgent, What, now,
};

use crate::args;
use crate::input::{self, origin, piped};
use crate::message;
use crate::output::{
    Cell, NOT_YET, Style, age, print, print_json, print_more, print_table, print_text, say, visible,
};
use crate::projects::snapshot;

pub fn delegate(args: args::Delegate) -> Result<ExitCode> {
    ensure!(
        input::agent().is_none(),
        "an agent can't delegate: do the work yourself, or say in your answer what is left to do"
    );
    if let Some(path) = args.paths.iter().find(|path| path.to_str().is_none()) {
        bail!("the name of {} is not UTF-8; rename it", path.display());
    }
    let brief = match (args.brief, args.file) {
        (Some(brief), _) => brief,
        (None, Some(path)) => input::file(&path)?,
        (None, None) => piped()?.unwrap_or_default(),
    };
    ensure!(
        !brief.trim().is_empty(),
        "the brief is empty; give it with --brief, -f or in the standard input"
    );
    let start = StartAgent {
        origin: origin(args.project)?,
        role: args.role,
        brief,
        files: args.paths,
        choice: choice(args.choice),
        notify: args.detach,
    };
    let mut client = Client::connect_or_start()?;
    let Reply::Agent(agent) = client.request(&Request::StartAgent(start))? else { bail!("unexpected reply") };
    if args.detach {
        print(&format!("{}\n", agent.id))?;
        if agent.delegated == Delegated::Notify {
            say("better-code tells you when it ends: go on with something else, or end your turn");
        }
        return Ok(ExitCode::SUCCESS);
    }
    say(&format!("agent {} started: {} with {}", agent.id, agent.role, runner(&agent)));
    wait(client, &agent.id, 0, args.timeout)
}

pub fn run(command: args::Agents) -> Result<ExitCode> {
    match command {
        args::Agents::Ls { all, json } => ls(all, json)?,
        args::Agents::Wait { agent, timeout } => {
            let started = now();
            let (client, agent) = find_agent(&agent)?;
            return wait(client, &agent.id, started, timeout);
        }
        args::Agents::Log { agent, follow } => log(&agent, follow)?,
        args::Agents::Stop { agent } => {
            let (mut client, Agent { id: agent, .. }) = find_agent(&agent)?;
            client.request(&Request::StopAgent { agent })?;
        }
        args::Agents::Commands { agent } => {
            let (_, agent) = find_agent(&agent)?;
            if agent.background.is_empty() {
                print("nothing in the background\n")?;
            } else {
                let row = |one: &BackgroundCommand| -> [Cell; 3] {
                    let id = one.tool.as_deref().unwrap_or("-");
                    [id.into(), age(now() - one.since).into(), (&*one.command).into()]
                };
                print_table(["ID", "RUNNING FOR", "COMMAND"], agent.background.iter().map(row).collect())?;
            }
        }
        args::Agents::StopCommand { agent, command } => {
            ensure!(
                input::agent().is_none(),
                "an agent can't stop a command: only the user can, from the app or with bcode"
            );
            let (mut client, Agent { id: agent, .. }) = find_agent(&agent)?;
            let origin = origin(None)?;
            let Reply::Text(text) = client.request(&Request::StopCommand { origin, agent, tool: command })?
            else {
                bail!("unexpected reply")
            };
            say(&text);
        }
        args::Agents::Switch { agent, choice: args } => {
            let (mut client, agent) = find_agent(&agent)?;
            let mut choice = choice(args);
            // Another model alone is another model of the same backend.
            choice.backend = choice.backend.or(Some(agent.backend));
            client.request(&Request::SwitchAgent { agent: agent.id, choice })?;
        }
        args::Agents::Rm { agent } => {
            let (mut client, Agent { id: agent, .. }) = find_agent(&agent)?;
            client.request(&Request::RemoveAgent { agent })?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn choice(args: args::Choice) -> AgentChoice {
    AgentChoice { backend: args.backend, model: args.model, effort: args.effort }
}

pub fn runner(agent: &Agent) -> String {
    match &agent.model {
        Some(model) => format!("{}/{model}", agent.backend),
        None => agent.backend.clone(),
    }
}

fn ls(all: bool, json: bool) -> Result<()> {
    let mut snapshot = snapshot(&mut Client::connect_or_start()?)?;
    snapshot.agents.retain(|agent| all || agent.active());
    if json {
        return print_json(&snapshot.agents);
    }
    if snapshot.agents.is_empty() {
        return print(if all { "no agents\n" } else { "no working agents\n" });
    }
    let rows = snapshot.agents.iter().map(|agent| row(&snapshot, agent)).collect();
    print_table(["ID", "STATE", "ROLE", "BACKEND", "PROJECT", "TITLE", "AGE", "DOING"], rows)
}

fn row(snapshot: &Snapshot, agent: &Agent) -> [Cell; 8] {
    let doing = agent.doing.as_deref().unwrap_or_default();
    let (state, style, doing) = match &agent.status {
        AgentStatus::Running if agent.waits => {
            let commands = agent.background.first().map_or("", |one| &*one.command);
            ("waiting", Style::Active, commands)
        }
        AgentStatus::Running => ("working", Style::Active, doing),
        AgentStatus::Stalled { detail, .. } => ("stalled", Style::Attention, &**detail),
        AgentStatus::Done => ("done", Style::Dim, ""),
        AgentStatus::Failed { error } => ("failed", Style::Dim, &**error),
        AgentStatus::Stopped => ("stopped", Style::Dim, ""),
        AgentStatus::Interrupted => ("interrupted", Style::Dim, ""),
    };
    [
        (&*agent.id).into(),
        Cell::new(state, style),
        (&*agent.role).into(),
        runner(agent).into(),
        snapshot.project(agent.project).map_or("", |p| &*p.name).into(),
        (&*agent.title).into(),
        age(now() - agent.started_at).into(),
        doing.into(),
    ]
}

pub fn find_agent(wanted: &str) -> Result<(Client, Agent)> {
    let mut client = Client::connect_or_start()?;
    if let Some(agent) = find(&snapshot(&mut client)?.agents, wanted)? {
        return Ok((client, agent.clone()));
    }
    // The core knows older agents than those it lists.
    match Client::connect()?.watch_agent(wanted) {
        Ok((agent, _)) => Ok((client, agent)),
        Err(e) => bail!("{e:#}; see `bcode agents ls --all`"),
    }
}

/// By id or the start of an id.
fn find<'a>(agents: &'a [Agent], wanted: &str) -> Result<Option<&'a Agent>> {
    ensure!(!wanted.is_empty(), "which agent? See `bcode agents ls --all`");
    if let Some(agent) = agents.iter().find(|a| a.id == wanted) {
        return Ok(Some(agent));
    }
    let found: Vec<_> = agents.iter().filter(|a| a.id.starts_with(wanted)).collect();
    if let [_, _, ..] = found[..] {
        let ids: Vec<_> = found.iter().map(|a| &*a.id).collect();
        bail!("\"{wanted}\" can be any of the agents {}; use the id", ids.join(", "));
    }
    Ok(found.first().copied())
}

/// What happens while an agent is followed.
enum Event {
    /// Who works and how it goes: in every connection, and when it changes.
    Agent(Box<Agent>),
    Update(AgentUpdate),
    /// The connection was lost; it is being retried.
    Lost,
    Signal,
    Failed(anyhow::Error),
}

/// Follows an agent, over reconnections, until its work is over or `until`.
fn follow(client: Client, id: &str, until: Instant) -> (Sender<Event>, Receiver<Event>) {
    let (tx, events) = channel();
    let (watcher, agent) = (tx.clone(), id.to_owned());
    thread::spawn(move || {
        if let Err(e) = watch_work(client, &agent, until, &watcher) {
            let _ = watcher.send(Event::Failed(e));
        }
    });
    (tx, events)
}

fn watch_work(mut client: Client, id: &str, until: Instant, events: &Sender<Event>) -> Result<()> {
    let mut seen = 0;
    loop {
        match client.watch_agent(id) {
            Err(e) if e.downcast_ref::<Refused>().is_some_and(|e| !e.stopping()) => return Err(e),
            Err(_) => {}
            Ok((agent, updates)) => {
                events.send(Event::Agent(agent.into()))?;
                // Every connection starts with everything that it did.
                let mut repeated = seen;
                for update in updates.map_while(Result::ok) {
                    let update = match update {
                        AgentUpdate::Entries(mut entries) => {
                            let skip = repeated.min(entries.len());
                            entries.drain(..skip);
                            repeated -= skip;
                            seen += entries.len();
                            AgentUpdate::Entries(entries)
                        }
                        end => end,
                    };
                    let over = matches!(update, AgentUpdate::End { .. });
                    events.send(Event::Update(update))?;
                    if over {
                        return Ok(());
                    }
                }
            }
        }
        events.send(Event::Lost)?;
        match Client::reconnect(until)? {
            Some(back) => client = back,
            None => return Ok(()),
        }
    }
}

/// A transcript doesn't tell that an agent is stalled.
fn watch_status(id: &str, until: Instant, events: &Sender<Event>) -> Result<()> {
    while let Some(client) = Client::reconnect(until)? {
        let mut listening = true;
        let _ = client.subscribe(|update| {
            let agent = match update {
                Update::Snapshot(snapshot) => snapshot.agent(id).cloned(),
                Update::Event(bc_proto::Event { change: Change::Agent(agent), .. }) if agent.id == id => {
                    Some(*agent)
                }
                _ => None,
            };
            listening = agent.is_none_or(|agent| events.send(Event::Agent(agent.into())).is_ok());
            listening
        });
        if !listening {
            break;
        }
    }
    Ok(())
}

/// Shows what an agent does from `since` on, and then its answer. The agent
/// goes on if this ends before.
pub fn wait(client: Client, id: &str, since: Millis, timeout: Duration) -> Result<ExitCode> {
    let until = Instant::now() + timeout;
    let (tx, events) = follow(client, id, until);
    catch_signals(tx.clone())?;
    let agent = id.to_owned();
    // If it fails, so does the other connection, which is the one that counts.
    thread::spawn(move || watch_status(&agent, until, &tx));
    let mut stalled = None;
    while let Ok(event) = events.recv_timeout(until.saturating_duration_since(Instant::now())) {
        match event {
            Event::Update(AgentUpdate::Entries(entries)) => {
                entries.iter().filter(|e| e.at >= since).filter_map(progress).for_each(|line| say(&line));
            }
            Event::Update(AgentUpdate::End { agent, answer }) => {
                let code = finish(&agent, answer);
                message::answered(id);
                return code;
            }
            Event::Agent(agent) => {
                let detail = match &agent.status {
                    AgentStatus::Stalled { detail, .. } => Some(detail.clone()),
                    _ => None,
                };
                if stalled != detail {
                    say(&match &detail {
                        Some(detail) => format!(
                            "agent {id} is stalled: {detail}. The user must decide: `bcode agents switch {id} --backend <name>` or `bcode agents stop {id}`"
                        ),
                        None => format!("agent {id} goes on with {}", runner(&agent)),
                    });
                    stalled = detail;
                }
            }
            Event::Lost => say("lost the connection to the core; waiting for it to be back"),
            Event::Signal => break,
            Event::Failed(e) => return Err(e),
        }
    }
    let state = if stalled.is_some() { "is stalled until the user decides" } else { "is still working" };
    let next = if message::left(id) {
        "Don't wait for it: better-code tells you when it ends. Go on with something else, or end your turn"
            .to_owned()
    } else {
        format!("Go on waiting with: bcode agents wait {id}")
    };
    print(&format!("Agent {id} {state}. {next}\n"))?;
    Ok(ExitCode::from(NOT_YET))
}

/// So that whoever is interrupted knows that the agent goes on.
#[cfg(unix)]
fn catch_signals(events: Sender<Event>) -> Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            let _ = events.send(Event::Signal);
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn catch_signals(_: Sender<Event>) -> Result<()> {
    Ok(())
}

fn finish(agent: &Agent, answer: Option<String>) -> Result<ExitCode> {
    let id = &agent.id;
    match answer.filter(|answer| !answer.trim().is_empty()) {
        Some(answer) => print_text(&answer)?,
        None if agent.status == AgentStatus::Done => say(&format!("agent {id} ended without an answer")),
        None => {}
    }
    match &agent.status {
        AgentStatus::Done => Ok(ExitCode::SUCCESS),
        AgentStatus::Failed { error } => {
            bail!("agent {id} failed: {}; see what it did with `bcode agents log {id}`", visible(error))
        }
        AgentStatus::Stopped => bail!("the user stopped agent {id}; ask them how to go on"),
        AgentStatus::Interrupted => {
            bail!("agent {id} was interrupted because the core stopped; delegate its work again")
        }
        AgentStatus::Running | AgentStatus::Stalled { .. } => bail!("unexpected end of agent {id}"),
    }
}

/// A line for what matters while waiting: what it writes is long, and its
/// answer comes at the end.
fn progress(entry: &Entry) -> Option<String> {
    const MAX: usize = 160;
    if !matches!(entry.what, What::Tool { .. } | What::Note { .. } | What::Phase { .. }) {
        return None;
    }
    let line = plain(entry).split_whitespace().collect::<Vec<_>>().join(" ");
    Some(match line.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    })
}

fn log(wanted: &str, to_the_end: bool) -> Result<()> {
    let (client, Agent { id, .. }) = find_agent(wanted)?;
    transcript(client, &id, to_the_end).map(drop)
}

/// Prints what an agent did, or everything until its work is over. Tells
/// whether there is still somebody reading.
pub fn transcript(client: Client, id: &str, to_the_end: bool) -> Result<bool> {
    /// How long an agent that works can take to say what it did until now.
    const PAST: Duration = Duration::from_millis(500);
    let started = now();
    // Followed for as long as it takes.
    let (_tx, events) = follow(client, id, Instant::now() + Duration::from_secs(365 * 86400));
    let mut working = false;
    loop {
        let event = if working && !to_the_end {
            let Ok(event) = events.recv_timeout(PAST) else { return Ok(true) };
            event
        } else {
            events.recv().context("the agent can't be followed")?
        };
        match event {
            Event::Agent(agent) => working = agent.active(),
            Event::Update(AgentUpdate::Entries(entries)) => {
                let text: String = entries.iter().map(plain).collect();
                if !print_more(&visible(&text))? {
                    return Ok(false);
                }
                if !to_the_end && working && entries.last().is_some_and(|e| e.at > started) {
                    return Ok(true);
                }
            }
            Event::Update(AgentUpdate::End { .. }) | Event::Signal => return Ok(true),
            Event::Lost => say("lost the connection to the core; waiting for it to be back"),
            Event::Failed(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str) -> Agent {
        Agent {
            id: id.into(),
            project: 1,
            session: None,
            role: "review".into(),
            title: "x".into(),
            cwd: "/".into(),
            backend: "claude".into(),
            model: None,
            effort: None,
            status: AgentStatus::Done,
            plan: None,
            doing: None,
            used_model: None,
            usage: Default::default(),
            started_at: 0,
            ended_at: None,
            stalled_at: None,
            background: vec![],
            waits: false,
            delegated: Default::default(),
        }
    }

    #[test]
    fn finds_agents_by_the_start_of_the_id() {
        let agents = ["a1", "a1b2", "c3d4"].map(agent);
        let id = |wanted| find(&agents, wanted).unwrap().map(|a| &*a.id);
        assert_eq!((id("a1"), id("c"), id("z")), (Some("a1"), Some("c3d4"), None));
        let error = |wanted| find(&agents, wanted).unwrap_err().to_string();
        assert_eq!(error("a"), "\"a\" can be any of the agents a1, a1b2; use the id");
        assert!(error("").contains("which agent"));
    }

    #[test]
    fn progress_is_a_line_for_each_thing() {
        let line = |what| progress(&Entry { at: 0, what });
        let tool = |summary: &str| What::Tool {
            id: "1".into(),
            name: "Bash".into(),
            summary: summary.into(),
            input: "all of it".into(),
        };
        assert_eq!(line(tool("cargo\n  test")).unwrap(), "→ Bash: cargo test");
        assert_eq!(line(tool("")).unwrap(), "→ Bash");
        let long = line(tool(&"ñ".repeat(500))).unwrap();
        assert!(long.ends_with("ñ…") && long.chars().count() == 161);
        assert_eq!(line(What::Phase { text: "check".into() }).unwrap(), "[bcode] ── check ──");
        assert_eq!(line(What::Note { text: "a\nb".into() }).unwrap(), "[bcode] a b");
        let result = What::ToolResult { id: "1".into(), output: "x".into(), error: false };
        for what in [What::Text { text: "x".into() }, What::Output { text: "x".into() }, result] {
            assert_eq!(line(what), None);
        }
    }
}
