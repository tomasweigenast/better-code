//! What a session and the agents that it delegated to write to each other.

use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use bc_client::{Client, Refused};
use bc_proto::{AgentMessage, Reply, Request, now};

use crate::agents::find_agent;
use crate::args;
use crate::input::{self, origin, required};
use crate::output::{Cell, NOT_YET, Style, age, print, print_json, print_text, print_whole_table, say};

/// How often it asks whether there is a message.
const POLL: Duration = Duration::from_millis(500);

pub fn run(command: args::Message) -> Result<ExitCode> {
    match command {
        args::Message::Send { to, text, wait: waits, timeout } => {
            let text =
                required(&text, "the message is empty; give it as an argument or in the standard input")?;
            if waits {
                only_agent()?;
            }
            let (mut client, to) = if to == "parent" {
                (Client::connect_or_start()?, to)
            } else {
                let (client, agent) = find_agent(&to)?;
                (client, agent.id)
            };
            client.request(&Request::SendMessage { origin: origin(None)?, to, text })?;
            if waits {
                return wait(client, timeout);
            }
            say("sent");
        }
        args::Message::Wait { timeout } => {
            only_agent()?;
            return wait(Client::connect_or_start()?, timeout);
        }
        args::Message::Ls { json } => ls(json)?,
    }
    Ok(ExitCode::SUCCESS)
}

/// A session is told by itself: it has nothing to wait for.
fn only_agent() -> Result<()> {
    ensure!(
        input::agent().is_some(),
        "only an agent can wait for a message: a session gets them by itself, so go on or end your turn"
    );
    Ok(())
}

fn received(client: &mut Client, request: &Request) -> Result<Vec<AgentMessage>> {
    let Reply::Messages(messages) = client.request(request)? else { bail!("unexpected reply") };
    Ok(messages)
}

fn wait(mut client: Client, timeout: Duration) -> Result<ExitCode> {
    let until = Instant::now() + timeout;
    let request = Request::Messages { origin: origin(None)?, agent: None, unread: true, waits: true };
    loop {
        match received(&mut client, &request) {
            Ok(messages) if messages.is_empty() => {}
            Ok(messages) => {
                let texts: Vec<_> = messages.into_iter().map(|message| message.text).collect();
                print_text(&texts.join("\n\n"))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(e) if e.downcast_ref::<Refused>().is_some_and(|e| !e.stopping()) => return Err(e),
            Err(_) => match Client::reconnect(until)? {
                Some(back) => client = back,
                None => break,
            },
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        thread::sleep(POLL.min(left));
    }
    print("No message yet. Don't send it again; go on waiting with: bcode message wait\n")?;
    Ok(ExitCode::from(NOT_YET))
}

/// After the answer of an agent was printed: the session needs no news of its
/// end, and gets here what the agent wrote before.
pub fn answered(agent: &str) {
    let Some(origin) = session_origin() else { return };
    let request = Request::Messages { origin, agent: Some(agent.into()), unread: true, waits: false };
    // Somebody else's agent, or a core that is gone: it is told twice at most.
    let messages = Client::connect().and_then(|mut client| received(&mut client, &request));
    for message in messages.unwrap_or_default() {
        if message.kind == bc_proto::MessageKind::Text {
            say(&format!("agent {agent} wrote: {}", message.text));
        }
    }
}

/// The session stops waiting for an agent. Whether it will be told of its end.
pub fn left(agent: &str) -> bool {
    let Some(origin) = session_origin() else { return false };
    let request = Request::NotifyEnd { origin, agent: agent.into() };
    Client::connect().and_then(|mut client| client.request(&request)).is_ok()
}

/// Only in a session, and not in one of its agents.
fn session_origin() -> Option<bc_proto::Origin> {
    origin(None).ok().filter(|origin| origin.session.is_some() && origin.agent.is_none())
}

fn ls(json: bool) -> Result<()> {
    let request = Request::Messages { origin: origin(None)?, agent: None, unread: false, waits: false };
    let messages = received(&mut Client::connect_or_start()?, &request)?;
    if json {
        return print_json(&messages);
    }
    if messages.is_empty() {
        return print("no messages\n");
    }
    print_whole_table(["ID", "FROM", "STATE", "AGE", "MESSAGE"], messages.iter().flat_map(rows).collect())
}

/// A row for each line of the message.
fn rows(message: &AgentMessage) -> Vec<[Cell; 5]> {
    let from = if message.to_agent { "parent" } else { &*message.agent };
    let state = if message.read { Cell::new("read", Style::Dim) } else { Cell::new("new", Style::Attention) };
    let mut head =
        Some([format!("m{}", message.id).into(), from.into(), state, age(now() - message.at).into()]);
    let row = |line: &str| {
        let [id, from, state, age] = head.take().unwrap_or_else(|| [(); 4].map(|()| "".into()));
        [id, from, state, age, line.into()]
    };
    message.text.trim().lines().map(row).collect()
}
