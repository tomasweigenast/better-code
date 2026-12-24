//! `bcode plan logs`: what the agents of a stage did, one after the other.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bc_client::{Client, Refused};
use bc_proto::{Agent, AgentStatus, PlanRef, PlanStatus, Reply, Request, Snapshot, StageStatus};

use super::work_name;
use crate::agents::{runner, transcript};
use crate::output::{print, print_more, say};
use crate::projects::snapshot;

/// Between two looks for new agents.
const PAUSE: Duration = Duration::from_millis(500);
const FOREVER: Duration = Duration::from_secs(365 * 86400);

/// Each agent is shown to its end before the next one, also those that work at
/// the same time.
pub fn logs(mut client: Client, work: &PlanRef, follow: bool) -> Result<()> {
    let mut shown: Vec<String> = vec![];
    let mut told = None;
    loop {
        let (snapshot, mut agents) = match look(&mut client, work) {
            Ok(seen) => seen,
            Err(e) if !follow || e.downcast_ref::<Refused>().is_some_and(|e| !e.stopping()) => return Err(e),
            Err(_) => {
                say("lost the connection to the core; waiting for it to be back");
                let Some(back) = Client::reconnect(Instant::now() + FOREVER)? else { return Ok(()) };
                client = back;
                continue;
            }
        };
        let session = session(&snapshot, work);
        if session.is_some() && session != told {
            if !print_more(&format!("{}\n", session.as_deref().unwrap_or_default()))? {
                return Ok(());
            }
            told = session;
        }
        agents.retain(|agent| !shown.contains(&agent.id));
        for agent in &agents {
            let head = format!("── {} {}, {}, {} ──\n", agent.role, agent.id, runner(agent), status(agent));
            if !print_more(&head)? || !transcript(Client::connect()?, &agent.id, follow)? {
                return Ok(());
            }
            shown.push(agent.id.clone());
        }
        // Another one may have started meanwhile.
        if !follow || (over(&snapshot, work) && agents.is_empty()) {
            break;
        }
        thread::sleep(PAUSE);
    }
    if shown.is_empty() && told.is_none() {
        print(&format!("no agent has worked on {} yet\n", work_name(work)))?;
    }
    Ok(())
}

/// The state goes first: if the work is over in it, no agent is missing.
fn look(client: &mut Client, work: &PlanRef) -> Result<(Snapshot, Vec<Agent>)> {
    let snapshot = snapshot(client)?;
    let request = Request::PlanAgents { plan: work.plan.clone(), stage: work.stage.clone() };
    let Reply::Agents(mut agents) = client.request(&request)? else { bail!("unexpected reply") };
    if work.stage.is_none() {
        // They are the ones of all the plan.
        agents.retain(|agent| agent.plan.as_ref() == Some(work));
    }
    Ok((snapshot, agents))
}

/// How to see the session that does a stage: it has no transcript.
fn session(snapshot: &Snapshot, work: &PlanRef) -> Option<String> {
    let id = snapshot.plan(&work.plan)?.stage(work.stage.as_deref()?)?.session.as_ref()?;
    Some(match snapshot.session(id) {
        Some(session) if session.running() => {
            format!("Session {id} does {}: open it with `bcode attach {id}`", work.flow())
        }
        Some(_) => {
            format!("Session {id}, which ended, did {}: open it with `bcode resume {id}`", work.flow())
        }
        None => format!("Session {id} did {}, and is gone", work.flow()),
    })
}

/// Whether nobody else will work on it, unless the user does something.
fn over(snapshot: &Snapshot, work: &PlanRef) -> bool {
    let Some(plan) = snapshot.plan(&work.plan) else { return true };
    if matches!(plan.status, PlanStatus::Draft | PlanStatus::Stopped | PlanStatus::Done) {
        return true;
    }
    match work.stage.as_deref() {
        Some(id) => plan
            .stage(id)
            .is_none_or(|stage| !(stage.status == StageStatus::Pending || stage.status.active())),
        None => plan.failed_step().is_some(),
    }
}

fn status(agent: &Agent) -> &'static str {
    match agent.status {
        AgentStatus::Running => "working",
        AgentStatus::Stalled { .. } => "stalled",
        AgentStatus::Done => "done",
        AgentStatus::Failed { .. } => "failed",
        AgentStatus::Stopped => "stopped",
        AgentStatus::Interrupted => "interrupted",
    }
}
