//! The board of a project, for a phone: what runs, what needs the user, and
//! what is left. It has no times, so the same state always gives the same text.

use bc_domain::waits::{self, State, Wait, flow, plan};
use bc_proto::{
    Agent, AgentStatus, Millis, Plan, PlanStatus, ProjectId, Session, SessionId, SessionKind, Snapshot,
    StageStatus,
};

use super::LIMIT;
use super::text::{clip, literal, one_line, truncate};

const MAX_SESSIONS: usize = 8;
const MAX_PLANS: usize = 4;
const MAX_AGENTS: usize = 4;
const MAX_WAITS: usize = 5;

pub(super) fn board(
    snapshot: &Snapshot,
    project: ProjectId,
    active: Option<&SessionId>,
    now: Millis,
) -> String {
    // Times are left out on purpose: `now` would change the text every second.
    let _ = now;
    let Some(found) = snapshot.project(project) else {
        return "<i>The project is not there any more.</i>".to_owned();
    };
    let mut lines = vec![format!("<b>{}</b>", literal(&clip(&one_line(&found.name), 100)))];

    let running: Vec<&Session> = snapshot
        .sessions
        .iter()
        .filter(|s| s.project == project && s.kind == SessionKind::Claude && s.running())
        .collect();
    let plans: Vec<&Plan> = snapshot
        .plans
        .iter()
        .filter(|p| p.project == project && matches!(p.status, PlanStatus::Running | PlanStatus::Closing))
        .collect();
    let agents: Vec<&Agent> = snapshot
        .agents
        .iter()
        .filter(|a| {
            a.project == project && matches!(a.status, AgentStatus::Running) && !waits::is_memory_work(a)
        })
        .collect();
    // Sessions are in the list above, with their state: only the rest here.
    let waiting: Vec<Wait> = waits::inbox(snapshot)
        .into_iter()
        .filter(|w| w.project() == project && !matches!(w, Wait::Session(_)))
        .collect();

    if running.is_empty() && plans.is_empty() && agents.is_empty() && waiting.is_empty() {
        lines.push("<i>Nothing is going on.</i>".to_owned());
        return truncate(&lines.join("\n"), LIMIT);
    }

    if !running.is_empty() {
        lines.push(String::new());
        for session in running.iter().take(MAX_SESSIONS) {
            lines.push(session_line(snapshot, session, active, running.len() > 1));
        }
        if running.len() > MAX_SESSIONS {
            lines.push(format!("<i>and {} more</i>", running.len() - MAX_SESSIONS));
        }
    }
    if !plans.is_empty() {
        lines.push(String::new());
        for p in plans.iter().take(MAX_PLANS) {
            lines.push(plan_line(p));
        }
        if plans.len() > MAX_PLANS {
            lines.push(format!("<i>and {} more</i>", plans.len() - MAX_PLANS));
        }
    }
    if !agents.is_empty() {
        lines.push(String::new());
        for agent in agents.iter().take(MAX_AGENTS) {
            lines.push(agent_line(agent));
        }
        if agents.len() > MAX_AGENTS {
            lines.push(format!("<i>and {} more</i>", agents.len() - MAX_AGENTS));
        }
    }
    if !waiting.is_empty() {
        lines.push(String::new());
        lines.push("<b>Waiting for you</b>".to_owned());
        for wait in waiting.iter().take(MAX_WAITS) {
            lines.push(wait_line(snapshot, wait));
        }
        if waiting.len() > MAX_WAITS {
            lines.push(format!("<i>and {} more</i>", waiting.len() - MAX_WAITS));
        }
    }
    truncate(&lines.join("\n"), LIMIT)
}

fn session_line(snapshot: &Snapshot, session: &Session, active: Option<&SessionId>, several: bool) -> String {
    let state = waits::state(session);
    let what = match flow::shown_stage(session, snapshot.session_flow(&session.id)) {
        Some(stage) => flow::stage(stage).to_owned(),
        None => match (state, &session.live.tool) {
            (State::Working, Some(tool)) => format!("{}: {}", state.describe(), clip(&one_line(tool), 60)),
            _ => state.describe(),
        },
    };
    let mark = match state {
        State::Permission | State::Waiting => "🟡",
        State::Working | State::Compacting => "🟢",
        _ => "⚪",
    };
    let arrow = if several && active == Some(&session.id) { "▸ " } else { "" };
    format!(
        "{arrow}{mark} <b>{}</b> · {}",
        literal(&clip(&one_line(&waits::label(session)), 60)),
        literal(&what),
    )
}

fn plan_line(p: &Plan) -> String {
    let done = p.stages.iter().filter(|stage| stage.status == StageStatus::Done).count();
    let mut line =
        format!("📋 <b>{}</b> · {done}/{} stages", literal(&clip(&one_line(p.label()), 60)), p.stages.len(),);
    if plan::waits_since(p).is_some() {
        line.push_str(" · needs you");
    }
    line
}

fn agent_line(agent: &Agent) -> String {
    let doing = agent
        .doing
        .as_deref()
        .map(|doing| format!(" · {}", literal(&clip(&one_line(doing), 60))))
        .unwrap_or_default();
    format!(
        "🤖 {}: {}{doing}",
        literal(&clip(&one_line(&agent.role), 40)),
        literal(&clip(&one_line(&agent.title), 60)),
    )
}

fn wait_line(snapshot: &Snapshot, wait: &Wait) -> String {
    let title = literal(&clip(&one_line(&wait.title(snapshot)), 60));
    let message = one_line(&wait.message());
    if message.is_empty() {
        format!("⏸ <b>{title}</b>")
    } else {
        format!("⏸ <b>{title}</b> · {}", literal(&clip(&message, 100)))
    }
}
