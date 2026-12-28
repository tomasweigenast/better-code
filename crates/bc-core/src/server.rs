//! One thread per connection, plus one for each stream.

use std::net::Shutdown;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};
use bc_proto::{AgentUpdate, Frame, Hello, Reply, Request, Size, UnixListener, UnixStream, receive, send};
use bc_term::Output;

use crate::memory::EXTRACTOR;
use crate::sessions::grid;
use crate::{Core, log};

/// Lines above the screen that a client gets when it attaches.
const HISTORY: usize = 10_000;

/// Bytes of a transcript that are sent at once.
const TRANSCRIPT_FRAME: usize = 256 << 10;

/// Accepts connections on a thread of its own, until the process ends.
pub fn accept(core: Arc<Core>, listener: UnixListener) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = core.config.home.join("core.sock");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    thread::Builder::new().name("accept".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let core = Arc::clone(&core);
            let spawned = thread::Builder::new().name("client".into()).spawn(move || {
                let _presence = core.enter();
                if let Err(e) = serve(&core, stream) {
                    log!("client: {e:#}");
                }
            });
            if let Err(e) = spawned {
                log!("client: {e}");
            }
        }
    })?;
    Ok(())
}

fn serve(core: &Arc<Core>, mut stream: UnixStream) -> Result<()> {
    // A different version is not refused here, so that a new client can still
    // stop an old core. The client decides.
    let Some(_) = receive::<Hello>(&mut stream)? else { return Ok(()) };
    send(&mut stream, &Hello::new())?;
    let mut ahead: Option<Ahead> = None;
    loop {
        let request = match ahead.take() {
            Some(ahead) => ahead.next(),
            None => receive(&mut stream),
        };
        let request: Request = match request {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(e) => {
                let _ = send(&mut stream, &Reply::Error(format!("{e:#}")));
                return Err(e);
            }
        };
        match request {
            Request::Subscribe => return subscribe(core, stream),
            Request::Attach { session, size } => match core.terminal(&session) {
                Ok(terminal) => {
                    send(&mut stream, &Reply::Ok)?;
                    return attach(core, &session, &terminal, size, stream);
                }
                Err(e) => send(&mut stream, &Reply::Error(format!("{e:#}")))?,
            },
            Request::WatchAgent { agent } => match core.existing_agent(&agent) {
                Ok(agent) => {
                    send(&mut stream, &Reply::Agent(Box::new(agent.clone())))?;
                    return watch_agent(core, &agent.id, stream);
                }
                Err(e) => send(&mut stream, &Reply::Error(format!("{e:#}")))?,
            },
            Request::WaitAnswer { question, millis } => {
                let reading = ahead.insert(Ahead::read(core, &stream)?);
                let answer = core.wait_answer(question, Some(Duration::from_millis(millis)), &reading.gone);
                let reply = answer.map_or_else(|e| Reply::Error(format!("{e:#}")), Reply::Answer);
                if reading.gone.load(Ordering::Relaxed) {
                    return Ok(());
                }
                send(&mut stream, &reply)?;
            }
            request => {
                let stop = matches!(request, Request::Shutdown { .. });
                let reply = handle(core, request).unwrap_or_else(|e| Reply::Error(format!("{e:#}")));
                let stop = stop && matches!(reply, Reply::Ok);
                send(&mut stream, &reply)?;
                if stop {
                    core.stop();
                }
            }
        }
    }
}

fn handle(core: &Arc<Core>, request: Request) -> Result<Reply> {
    Ok(match request {
        Request::Snapshot => Reply::Snapshot(core.snapshot()),
        Request::Shutdown { force } => {
            let snapshot = core.snapshot();
            let sessions = snapshot.sessions.iter().filter(|s| s.running()).count();
            let agents = snapshot.agents.iter().filter(|a| a.active() && a.role != EXTRACTOR).count();
            let mut busy = vec![];
            if sessions > 0 {
                busy.push(format!("{sessions} session(s) are running"));
            }
            if agents > 0 {
                busy.push(format!("{agents} agent(s) are working"));
            }
            anyhow::ensure!(force || busy.is_empty(), busy.join(" and "));
            Reply::Ok
        }
        Request::CreateProject { name, folders } => Reply::Project(core.create_project(&name, folders)?),
        Request::RenameProject { project, name } => Reply::Project(core.rename_project(project, &name)?),
        Request::DeleteProject { project } => {
            core.delete_project(project)?;
            Reply::Ok
        }
        Request::AddFolder { project, folder } => Reply::Project(core.add_folder(project, folder)?),
        Request::UpdateFolder { folder, alias, primary } => {
            Reply::Project(core.update_folder(folder, alias.as_deref(), primary)?)
        }
        Request::RemoveFolder { folder } => Reply::Project(core.remove_folder(folder)?),
        Request::Resolve { directory, project } => {
            let (project, folder) = core.resolve(&directory, project.as_deref())?;
            Reply::Resolved { project, folder }
        }
        Request::StartSession(start) => Reply::Session(Box::new(core.start_session(start)?)),
        Request::Resume { session, size } => {
            let resumed = core.resume_session(&session, size)?;
            core.flow_session_resumed(&session);
            Reply::Session(Box::new(resumed))
        }
        Request::Send { session, text, submit } => {
            core.send_text(&session, &text, submit)?;
            Reply::Ok
        }
        Request::AnswerPermission { session, permission, answer } => {
            core.answer_permission(&session, permission, answer)?;
            Reply::Ok
        }
        Request::Seen { session, since } => {
            core.seen(&session, since)?;
            Reply::Ok
        }
        Request::Kill { session } => {
            core.kill_session(&session)?;
            Reply::Ok
        }
        Request::RenameSession { session, name } => {
            core.rename_session(&session, name)?;
            Reply::Ok
        }
        Request::RemoveSession { session } => {
            core.remove_session(&session)?;
            Reply::Ok
        }
        Request::ReadScreen { session, history } => {
            Reply::Text(core.terminal(&session)?.lock().text(history))
        }
        Request::Hook { session, run, event, payload } => {
            Reply::Hook(core.hook(&session, run, &event, &payload)?)
        }
        Request::StatusLine { session, run, payload } => {
            core.status_line(&session, run, &payload);
            Reply::Ok
        }
        Request::Ask { origin, text, choices, risks } => {
            Reply::Question(core.ask(&origin, &text, choices, risks)?)
        }
        Request::Answer { question, answer } => {
            core.answer(question, &answer)?;
            Reply::Ok
        }
        Request::DismissQuestion { question } => {
            core.dismiss(question)?;
            Reply::Ok
        }
        Request::StartAgent(start) => Reply::Agent(Box::new(core.start_agent(start)?)),
        Request::SendMessage { origin, to, text } => {
            Reply::Messages(vec![core.send_message(&origin, &to, &text)?])
        }
        Request::Messages { origin, agent, unread, waits } => {
            Reply::Messages(core.messages(&origin, agent.as_deref(), unread, waits)?)
        }
        Request::NotifyEnd { origin, agent } => {
            core.notify_end(&origin, &agent)?;
            Reply::Ok
        }
        Request::StopAgent { agent } => {
            core.stop_agent(&agent)?;
            Reply::Ok
        }
        Request::StopCommand { origin, agent, tool } => {
            Reply::Text(core.stop_command(&origin, &agent, tool.as_deref())?)
        }
        Request::SwitchAgent { agent, choice } => {
            core.switch_agent(&agent, choice, None)?;
            Reply::Ok
        }
        Request::RemoveAgent { agent } => {
            core.remove_agent(&agent)?;
            Reply::Ok
        }
        Request::Backends => Reply::Backends(core.backends()?),
        Request::SetBackend { name, spec } => {
            core.set_backend(&name, spec)?;
            Reply::Ok
        }
        Request::Memory { origin, action } => core.memory(&origin, action)?,
        Request::AddNote { origin, note } => Reply::Notes(vec![core.add_note(&origin, note)?]),
        Request::DismissRisk { origin, risk, reason } => {
            core.dismiss_risk(&origin, &risk, &reason)?;
            Reply::Ok
        }
        Request::Notes { origin } => Reply::Notes(core.notes(&origin)?),
        Request::AddTask { project, text, session } => {
            Reply::Task(core.add_task(project, &text, session.as_deref())?)
        }
        Request::UpdateTask { task, text, session } => {
            Reply::Task(core.update_task(task, &text, session.as_deref())?)
        }
        Request::MoveTask { task, to } => {
            core.move_task(task, to)?;
            Reply::Ok
        }
        Request::RemoveTask { task } => {
            core.remove_task(task)?;
            Reply::Ok
        }
        Request::StartFlow { session, start } => Reply::Flow(Box::new(core.start_flow(&session, start)?)),
        Request::StopFlow { flow } => {
            core.stop_flow(&flow)?;
            Reply::Ok
        }
        Request::Ready { origin, summary, review } => {
            let (flow, missing) = core.ready(&origin, &summary, review.as_deref())?;
            Reply::Ready { flow: Box::new(flow), missing }
        }
        Request::Changes { origin } => core.project_changes(&origin)?,
        Request::ReadChanges { origin, files, part } => {
            Reply::Diff(core.read_changes(&origin, &files, part)?)
        }
        Request::Propose { origin, repo, message } => {
            core.propose(&origin, repo.as_deref(), &message)?;
            Reply::Ok
        }
        Request::DecideChecks { origin, flow, revision, how } => {
            core.decide_checks(&origin, &flow, revision, how)?;
            Reply::Ok
        }
        Request::SessionChecks { origin, how, why } => {
            core.session_checks(&origin, how, why.as_deref())?;
            Reply::Ok
        }
        Request::Approve { origin, flow, revision, commits } => {
            core.approve_flow(&origin, &flow, revision, commits)?;
            Reply::Ok
        }
        Request::Reject { flow, revision, feedback } => {
            core.reject(&flow, revision, &feedback)?;
            Reply::Ok
        }
        Request::Diff { flow, root, path } => Reply::Text(core.diff(&flow, &root, path.as_deref())?),
        Request::SetConfig { origin, project, config } => {
            Reply::Project(core.set_config(&origin, project, config)?)
        }
        Request::PutPlanFile { origin, plan, file, text } => {
            core.put_plan_file(&origin, &plan, &file, &text)?;
            Reply::Ok
        }
        Request::PlanFile { origin, plan, file } => Reply::Text(core.plan_file(&origin, &plan, &file)?),
        Request::PlanFiles { origin, plan } => Reply::Names(core.plan_files(&origin, &plan)?),
        Request::PlanDir { origin, plan } => Reply::Text(core.plan_dir_of(&origin, &plan)?),
        Request::CheckPlan { origin, source } => {
            Reply::PlanCheck(Box::new(core.check_plan(&origin, source)?))
        }
        Request::SubmitPlan { origin, source, start } => {
            Reply::Plan(Box::new(core.submit_plan(&origin, source, start)?))
        }
        Request::StartPlan { origin, plan } => {
            core.start_plan(&origin, &plan, None)?;
            Reply::Ok
        }
        Request::CancelPlan { origin, plan, stage } => {
            core.cancel_plan(&origin, &plan, stage.as_deref())?;
            Reply::Ok
        }
        Request::RetryPlan { origin, plan, stage } => {
            core.retry_plan(&origin, &plan, stage.as_deref(), None)?;
            Reply::Ok
        }
        Request::Criterion { origin, number, met, basis } => {
            core.answer_criterion(&origin, number, met, &basis)?;
            Reply::Ok
        }
        Request::SetCriteria { origin, plan, stages } => {
            Reply::Plan(Box::new(core.set_criteria(&origin, &plan, &stages)?))
        }
        Request::EditStage { origin, plan, stage } => {
            Reply::Plan(Box::new(core.edit_stage(&origin, &plan, &stage)?))
        }
        Request::EditPlan { origin, plan, settings } => {
            Reply::Plan(Box::new(core.edit_plan(&origin, &plan, &settings)?))
        }
        Request::SetCheckAgent { origin, plan, kind, choice, everywhere } => {
            Reply::Plan(Box::new(core.set_check_agent(&origin, &plan, kind, &choice, everywhere)?))
        }
        Request::SwitchStage { origin, plan, stage, to } => {
            core.switch_stage(&origin, &plan, &stage, &to)?;
            Reply::Ok
        }
        Request::CleanPlan { origin, plan, force } => Reply::Cleaned(core.clean_plan(&origin, &plan, force)?),
        Request::RemovePlan { origin, plan, force } => core.remove_plan(&origin, &plan, force)?,
        Request::StageChanges { plan, stage } => core.stage_changes(&plan, &stage)?,
        Request::StageDiff { plan, stage, repo, path } => {
            Reply::Text(core.stage_diff(&plan, &stage, &repo, path.as_deref())?)
        }
        Request::PlanAgents { plan, stage } => Reply::Agents(core.plan_agents(&plan, stage.as_deref())?),
        Request::AgentHook { agent, event, payload } => {
            Reply::Hook(core.agent_hook(&agent, &event, &payload)?)
        }
        Request::Telegram { origin, action } => core.telegram_request(&origin, action)?,
        Request::SetColors { dark } => {
            core.set_colors(dark)?;
            Reply::Ok
        }
        Request::GetUi { key } => Reply::Value(core.store.ui(&key)?),
        Request::SetUi { key, value } => {
            core.store.set_ui(&key, &value)?;
            Reply::Ok
        }
        Request::Presets => Reply::Presets(core.presets()?),
        Request::Settings => Reply::Settings(core.settings()),
        Request::ChangeSettings { origin, changes } => {
            Reply::Settings(core.change_settings(&origin, &changes)?)
        }
        Request::Prompts => Reply::Prompts(core.prompt_list()?),
        Request::SetPrompt { origin, key, text } => {
            core.set_prompt(&origin, &key, text.as_deref())?;
            Reply::Ok
        }
        Request::ExportConfig => Reply::Text(core.export_config()?),
        Request::ImportConfig { origin, text } => Reply::Imported(core.import_config(&origin, &text)?),
        Request::Usage { filter, by } => Reply::Usage(core.usage_report(filter, by)?),
        Request::Subscribe
        | Request::Attach { .. }
        | Request::WatchAgent { .. }
        | Request::WaitAnswer { .. } => unreachable!("they take the connection"),
    })
}

/// Reads the next request while the last one is not answered yet. It is how
/// we notice that a client left.
struct Ahead {
    request: JoinHandle<Result<Option<Request>>>,
    gone: Arc<AtomicBool>,
}

impl Ahead {
    fn read(core: &Arc<Core>, stream: &UnixStream) -> Result<Self> {
        let mut stream = stream.try_clone()?;
        let gone = Arc::new(AtomicBool::new(false));
        let (core, left) = (Arc::clone(core), Arc::clone(&gone));
        let request = thread::Builder::new().name("client-gone".into()).spawn(move || {
            let request = receive(&mut stream);
            if !matches!(request, Ok(Some(_))) {
                // With the lock, so that nobody misses it just before waiting.
                let _state = core.state();
                left.store(true, Ordering::Relaxed);
                core.changed.notify_all();
            }
            request
        })?;
        Ok(Self { request, gone })
    }

    fn next(self) -> Result<Option<Request>> {
        self.request.join().unwrap_or_else(|_| anyhow::bail!("the reading thread failed"))
    }
}

/// Everything that an agent did, from the store: whoever reads slowly delays
/// nobody else.
fn watch_agent(core: &Arc<Core>, id: &str, mut stream: UnixStream) -> Result<()> {
    let ahead = Ahead::read(core, &stream)?;
    let mut seen = 0;
    let mut over = false;
    while !ahead.gone.load(Ordering::Relaxed) {
        let entries = core.store.entries(id, seen, TRANSCRIPT_FRAME)?;
        if !entries.is_empty() {
            seen += entries.len() as u64;
            if send(&mut stream, &AgentUpdate::Entries(entries)).is_err() {
                break;
            }
        } else if over {
            let (agent, answer) = (Box::new(core.existing_agent(id)?), core.store.agent_answer(id)?);
            let _ = send(&mut stream, &AgentUpdate::End { agent, answer });
            break;
        } else {
            over = !core.wait_entries(id, seen, &ahead.gone);
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    Ok(())
}

fn subscribe(core: &Core, mut stream: UnixStream) -> Result<()> {
    let (snapshot, wake, events) = core.subscribe(stream.try_clone()?);
    let mut reader = stream.try_clone()?;
    thread::Builder::new().name("client-gone".into()).spawn(move || {
        // Nothing else comes from the client: this returns when it leaves.
        let _ = Frame::read(&mut reader);
        let _ = wake.send(None);
    })?;
    send(&mut stream, &Reply::Snapshot(snapshot))?;
    // If the client is too slow the core closes the stream, and sending fails.
    while let Ok(Some(event)) = events.recv() {
        if send(&mut stream, &event).is_err() {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    Ok(())
}

fn attach(
    core: &Arc<Core>,
    session: &str,
    terminal: &bc_term::Terminal,
    size: Size,
    mut stream: UnixStream,
) -> Result<()> {
    let mut size = grid(size);
    if terminal.exit().is_none() {
        terminal.resize(size);
    }
    let watcher = terminal.watch(HISTORY);
    let stopper = watcher.stopper();
    let mut writer = stream.try_clone()?;
    let writing = thread::Builder::new().name("attach".into()).spawn(move || {
        for output in watcher {
            let frame = match output {
                Output::Bytes(bytes) => Frame::Output(bytes.to_vec()),
                Output::Screen(bytes) => Frame::Screen(bytes),
                Output::Size(s) => Frame::Size(Size {
                    cols: s.cols,
                    rows: s.rows,
                    cell_width: s.cell_width,
                    cell_height: s.cell_height,
                }),
                Output::Exit(code) => Frame::Exit(code),
            };
            if frame.write(&mut writer).is_err() {
                break;
            }
        }
        // Ends the reading side below, unless it ended first.
        let _ = writer.shutdown(Shutdown::Both);
    })?;
    // An error here is a client that left in the middle of something.
    while let Ok(Some(frame)) = Frame::read(&mut stream) {
        match frame {
            Frame::Input(bytes) => {
                // The size follows whoever is typing.
                terminal.resize(size);
                core.typed(session, &bytes);
                terminal.write(bytes);
            }
            Frame::Size(new) => {
                size = grid(new);
                terminal.resize(size);
            }
            _ => break,
        }
    }
    stopper.stop();
    let _ = stream.shutdown(Shutdown::Both);
    writing.join().ok().context("the attach thread failed")
}
