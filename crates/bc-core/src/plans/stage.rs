//! A stage from its worktrees to its commits. What happens in between is up to
//! its [flow](crate::flow).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use bc_agents::Role;
use bc_domain::plan::{self, Place, StageRun};
use bc_domain::{Machine, Message};
use bc_proto::{
    AgentChoice, AgentStatus, CommitInfo, Executor, Flow, Plan, PlanRef, PlanStatus, SessionId, SessionKind,
    Size, Stage, StageKind, StageRepo, StageStatus, StepKind, TestsBy, now,
};

use crate::agents::NewAgent;
use crate::core::State;
use crate::flow::{FlowState, revision, working_agents};
use crate::git::{Base, Git};
use crate::live::clip;
use crate::sessions::NewSession;
use crate::{Core, log};

use super::merge::Work;
use super::places;

/// Of the prompt of each stage, for who checks several of them.
const PROMPT_MAX: usize = 4000;
/// How long a session has to end, also if it has to be killed.
const SESSION_END_TIME: Duration = Duration::from_secs(8);
/// Files that a warning names.
const NAMED: usize = 5;

/// A repository that a stage needs.
struct Need {
    root: PathBuf,
    name: String,
    declared: bool,
    base: String,
    /// The work of the stages that it depends on.
    work: Vec<Done>,
}

/// What a stage left in a repository.
pub(super) struct Done {
    pub tip: String,
    pub since: String,
    /// Of its own commits, the last one.
    title: Option<String>,
}

impl Done {
    /// None if it changed nothing, itself or the ones before.
    pub fn of(repo: &StageRepo, base: &str) -> Option<Self> {
        let tip = repo.tip.clone().filter(|tip| tip != base)?;
        let since = repo.since.clone().unwrap_or_else(|| base.to_owned());
        Some(Self { tip, since, title: repo.commits.last().map(|commit| commit.title.clone()) })
    }

    /// What it is called when it is merged.
    pub fn title(&self, git: &Git, root: &Path) -> Result<String> {
        self.title.clone().map_or_else(|| git.title(root, &self.tip), Ok)
    }
}

/// The ones that no other has already: a stage starts with what it depends on,
/// and there is no need to solve twice what it solved.
pub(super) fn latest(git: &Git, root: &Path, all: Vec<Done>) -> Result<Vec<Done>> {
    let mut latest = vec![];
    for (i, done) in all.iter().enumerate() {
        let mut others = all.iter().enumerate().filter(|(j, _)| *j != i);
        let is_in = others.find_map(|(j, other)| match other.tip == done.tip {
            true => (j < i).then_some(Ok(())),
            false => match git.is_ancestor(root, &done.tip, &other.tip) {
                Ok(true) => Some(Ok(())),
                Ok(false) => None,
                Err(e) => Some(Err(e)),
            },
        });
        match is_in {
            None => latest.push(i),
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(e),
        }
    }
    let all = all.into_iter().enumerate();
    Ok(all.filter(|(i, _)| latest.contains(i)).map(|(_, done)| done).collect())
}

/// What a stage needs, in the order of the places.
fn needs(plan: &Plan, stage: &str, places: &[Place]) -> Result<Vec<Need>> {
    let spec = plan.spec.stage(stage).context("the plan has no such stage")?;
    let declared = plan::declared_repos(&plan.spec, stage, places);
    let mut needs = vec![];
    for repo in &plan.repos {
        let is_declared = declared.iter().any(|other| other.root == repo.root);
        let base = repo.base.clone().with_context(|| format!("{} has no commit to start from", repo.name))?;
        let order = plan::merge_order(&plan.spec).into_iter().filter(|id| spec.depends_on.contains(id));
        let work = order.filter_map(|id| {
            let done = plan.stage(&id)?.repos.iter().find(|other| other.root == repo.root)?;
            Done::of(done, &base)
        });
        let work: Vec<_> = work.collect();
        if is_declared || !work.is_empty() {
            let (root, name) = (repo.root.clone(), repo.name.clone());
            needs.push(Need { root, name, declared: is_declared, base, work });
        }
    }
    let known = |root: &Path| plan.repos.iter().any(|repo| repo.root == root);
    if let Some(repo) = declared.iter().find(|repo| !known(&repo.root)) {
        bail!("the repository {} is not part of the plan: change the folders of the stage", repo.name);
    }
    Ok(needs)
}

impl Core {
    // Its worktrees.

    /// Prepares a stage that has just begun, and has it done.
    pub(super) fn spawn_stage(self: &Arc<Self>, plan: &str, stage: &str, attempt: u32) {
        let of = PlanRef::stage(plan, stage);
        self.spawn(&of.flow(), move |core, id| {
            let Some(_alone) = core.alone(id) else { return };
            let Err(error) = core.prepare(&of, attempt) else { return };
            let mut state = core.state();
            if is_preparing(&state, &of, attempt) && !state.closing {
                let stage = of.stage.as_deref().unwrap_or_default();
                core.change_plan_or_log(&mut state, &of.plan, |plan| {
                    plan::failed(&mut plan.plan, stage, StageStatus::Failed, &format!("{error:#}"), now());
                });
            }
        });
    }

    fn prepare(self: &Arc<Self>, of: &PlanRef, attempt: u32) -> Result<()> {
        let stage = of.stage.as_deref().context("it is not a stage")?;
        let needed = |state: &State| !state.closing && is_preparing(state, of, attempt);
        if !needed(&self.state()) {
            return Ok(());
        }
        let plan = self.state().plan(&of.plan)?.plan.clone();
        let project = self.store.project(plan.project)?;
        let places = places(&project);
        let run = plan::resolve(&plan.spec, stage, &project.config, &places);
        let run = run.context("the plan has no such stage")?;
        for mut need in needs(&plan, stage, &places)? {
            need.work = latest(&self.git(), &need.root, need.work)?;
            let ready = self.prepare_repo(of, &run, &need, &needed);
            if !ready.with_context(|| need.name.clone())? {
                return Ok(());
            }
        }
        let about = self.about(&plan, plan::ancestors(&plan.spec, stage), &run.prompt)?;

        let mut state = self.state();
        if !needed(&state) {
            return Ok(());
        }
        let known = state.plan(&of.plan)?.plan.stage(stage).context("the plan has no such stage")?;
        let repos = known.repos.clone();
        let base = |repo: &StageRepo| {
            (repo.worktree.clone(), Base { head: repo.start.clone(), changed: BTreeMap::new() })
        };
        let bases: BTreeMap<_, _> = repos.iter().map(base).collect();
        let planned = |repo: &StageRepo| {
            let message = plan::message_for(&run.commit, &repo.root, &places)?;
            Some((repo.worktree.clone(), message.to_owned()))
        };
        let planned: BTreeMap<_, _> = repos.iter().filter_map(planned).collect();
        let config = run.config(&plan.spec, &project.config);
        let is_task = run.kind == StageKind::Task;
        let id = of.flow();
        if state.flows.contains_key(&id) {
            self.change_plan(&mut state, &of.plan, |plan| {
                plan::running(&mut plan.plan, stage);
                Ok(())
            })?;
            return self.step(&mut state, &id, |flow, config| {
                for (root, base) in bases {
                    flow.base.entry(root).or_insert(base);
                }
                (flow.planned, flow.nudged) = (planned, false);
                if flow.flow().stage != Stage::Stopped {
                    // The core stopped just before.
                    return Ok(flow.machine.resume(flow.commits(), config));
                }
                Ok(flow.machine.go_on(is_task.then(|| run.prompt.clone()), config))
            });
        }
        if repos.is_empty() {
            return self.change_plan(&mut state, &of.plan, |plan| {
                if let Some(stage) = plan.plan.stage_mut(stage) {
                    stage.warnings =
                        vec!["What it depends on changed nothing: there was nothing to check.".into()];
                }
                plan::done(&mut plan.plan, stage, now());
                Ok(())
            });
        }
        ensure!(is_task || !config.checks.is_empty(), "it is a checkpoint and has no checks to run");
        let settled = state.plan(&of.plan)?.settled.clone();
        let (machine, actions) = if is_task {
            Machine::stage(of.clone(), project.id, run.prompt.clone(), settled)
        } else {
            Machine::checkpoint(of.clone(), project.id, about, &config, settled)
        };
        let mut flow = FlowState::new(machine, bases);
        flow.planned = planned;
        self.begin(&mut state, flow, None)?;
        self.change_plan(&mut state, &of.plan, |plan| {
            plan::running(&mut plan.plan, stage);
            Ok(())
        })?;
        self.perform(&state, &id, actions);
        Ok(())
    }

    /// The worktree of a stage in a repository, with all the work that it
    /// depends on. False if nobody needs it any more.
    fn prepare_repo(
        self: &Arc<Self>,
        of: &PlanRef,
        run: &StageRun,
        need: &Need,
        needed: &dyn Fn(&State) -> bool,
    ) -> Result<bool> {
        let (git, root) = (self.git(), need.root.as_path());
        let (branch, known) = {
            let state = self.state();
            let stage = state.stage(of).context("the plan has no such stage")?;
            (stage.branch.clone(), stage.repos.iter().find(|repo| repo.root == root).cloned())
        };
        let path = known.as_ref().map_or_else(|| self.tree(of, &need.name), |repo| repo.worktree.clone());
        let is_there = || path.is_dir() && git.branch(&path).ok().flatten().as_ref() == Some(&branch);
        if known.as_ref().is_some_and(|repo| repo.start.is_some()) {
            if !is_there() {
                git.restore_worktree(root, &path, &branch)?;
            }
            return self.save_repo(of, root, |repo| repo.declared = need.declared).map(|()| true);
        }
        let mut merging = false;
        if known.is_none() {
            // From now on, whatever has that name is ours.
            ensure!(git.tip(root, &branch)?.is_none(), "there is already a branch {branch}");
            let repo = StageRepo {
                root: root.to_owned(),
                name: need.name.clone(),
                worktree: path.clone(),
                declared: need.declared,
                start: None,
                since: None,
                tip: None,
                commits: vec![],
            };
            self.change_plan(&mut self.state(), &of.plan, |plan| {
                let stage = of.stage.as_deref().and_then(|stage| plan.plan.stage_mut(stage));
                stage.context("the plan has no such stage")?.repos.push(repo);
                Ok(())
            })?;
        } else {
            // Somebody may be in the middle of solving a conflict there.
            merging = is_there() && self.is_merging(of, &path);
        }
        if !merging && (!is_there() || git.reset(&path).is_err()) {
            git.discard_worktree(root, &path)?;
            if git.tip(root, &branch)?.is_some() {
                git.delete_branch(root, &branch)?;
            }
            let at = need.work.first().map_or(&need.base, |work| &work.tip);
            git.add_worktree(root, &path, &branch, at)?;
        }
        for done in &need.work {
            let title = done.title(&git, root)?;
            let work = Work { of, root, worktree: &path, commit: &done.tip, title: &title };
            if !self.bring(&work, needed)? {
                return Ok(false);
            }
        }
        let start = git.head(&path)?.context("the worktree has no commits")?;
        let since = if run.kind == StageKind::Task {
            start.clone()
        } else {
            // Before all that it puts together.
            let mut since: Option<String> = None;
            for done in &need.work {
                since = Some(match since {
                    None => done.since.clone(),
                    Some(since) => git.merge_base(root, &since, &done.since)?.unwrap_or(need.base.clone()),
                });
            }
            since.unwrap_or_else(|| start.clone())
        };
        self.save_repo(of, root, |repo| (repo.start, repo.since) = (Some(start), Some(since)))?;
        Ok(true)
    }

    fn save_repo(
        self: &Arc<Self>,
        of: &PlanRef,
        root: &Path,
        change: impl FnOnce(&mut StageRepo),
    ) -> Result<()> {
        self.change_plan(&mut self.state(), &of.plan, |plan| {
            let stage = of.stage.as_deref().and_then(|stage| plan.plan.stage_mut(stage));
            let repo = stage.and_then(|stage| stage.repos.iter_mut().find(|repo| repo.root == root));
            change(repo.context("the stage does not have that repository")?);
            Ok(())
        })
    }

    // Who does it.

    /// What was asked in some stages, for who checks them together.
    pub(super) fn about(&self, plan: &Plan, stages: Vec<String>, prompt: &str) -> Result<String> {
        let stages = stages.iter().filter_map(|id| plan.spec.stage(id));
        let stages = stages.filter(|stage| stage.kind == StageKind::Task).map(|stage| {
            let title = if stage.title.is_empty() { &stage.id } else { &stage.title };
            format!("## {title}\n{}", clip(&stage.prompt, PROMPT_MAX))
        });
        let stages = stages.collect::<Vec<_>>().join("\n\n");
        self.prompts().render("plan.checkpoint", &[("prompt", prompt), ("stages", &stages)])
    }

    /// An agent that works for a plan: where the files of the stage are, or in
    /// one of its worktrees, when the others may not be there yet.
    pub(crate) fn stage_agent(
        &self,
        of: &PlanRef,
        role: Role,
        title: String,
        brief: String,
        choice: AgentChoice,
        cwd: Option<PathBuf>,
    ) -> Result<NewAgent> {
        let project = self.state().plan(&of.plan)?.plan.project;
        let project = self.store.project(project)?;
        let folders = self.state().folders(of, &project)?;
        let cwd = cwd.map_or_else(|| folders.cwd(), Ok)?;
        let others = Some(folders.besides(&cwd));
        let new = NewAgent::new(project, role, title, brief, cwd);
        Ok(NewAgent { plan: Some(of.clone()), others, choice, ..new })
    }

    /// Who writes the tests, as the prompts say it.
    pub(crate) fn tests_by(&self, flow: &Flow) -> &'static str {
        let run = flow.plan.as_ref().and_then(|of| self.stage_run(&self.state(), of));
        let run = run.filter(|run| run.kind == StageKind::Task);
        match run.filter(|run| run.checks.iter().flatten().any(|step| step.kind == StepKind::Tests)) {
            None => "",
            Some(StageRun { tests_by: TestsBy::Check, .. }) => "check",
            Some(StageRun { tests_by: TestsBy::Implementer, .. }) => "implementer",
        }
    }

    pub(crate) fn tell_stage(self: &Arc<Self>, id: &str, at: u64, message: &Message) {
        let tell = || -> Result<()> {
            let state = self.state();
            let Some(flow) = state.flows.get(id).filter(|flow| flow.flow().revision == at).cloned() else {
                return Ok(());
            };
            let of = flow.flow().plan.clone().context("it is not part of a plan")?;
            let run = self.stage_run(&state, &of);
            drop(state);
            match run {
                Some(run) if run.executor == Executor::Session => {
                    self.tell_session(id, at, &flow, &of, message)
                }
                Some(run) => self.tell_agent(id, at, &flow, &of, run.agent, message),
                None => {
                    // At the end, whoever does what does not say it.
                    let agent = self.state().plan(&of.plan)?.plan.spec.defaults.agent.clone();
                    self.tell_agent(id, at, &flow, &of, agent, message)
                }
            }
        };
        if let Err(e) = tell() {
            self.stop_stage(id, at, &format!("{e:#}"));
        }
    }

    fn stop_stage(self: &Arc<Self>, id: &str, at: u64, reason: &str) {
        self.step_at(id, at, |flow, _| {
            flow.machine.stopped(reason);
            vec![]
        });
    }

    fn tell_session(
        self: &Arc<Self>,
        id: &str,
        at: u64,
        flow: &FlowState,
        of: &PlanRef,
        message: &Message,
    ) -> Result<()> {
        let session = self.stage_session(of)?;
        let mine = self.step_at(id, at, |flow, _| {
            flow.machine.flow_mut().session = Some(session.clone());
            vec![]
        });
        if !mine {
            return Ok(());
        }
        let text = match flow.told.as_ref() == Some(&session) {
            true => self.wording(message)?,
            false => self.whole_wording(flow, of, message)?,
        };
        self.say(id, at, &session, &self.with_ready(message, &text)?, None)?;
        self.step_or_log(&mut self.state(), id, |flow, _| {
            if flow.flow().session.as_ref() == Some(&session) {
                flow.told = Some(session.clone());
            }
            vec![]
        });
        Ok(())
    }

    /// The session of a stage: the one that it has, back if it ended, or a new one.
    fn stage_session(self: &Arc<Self>, of: &PlanRef) -> Result<SessionId> {
        let (last, project) = {
            let state = self.state();
            let own = state.flows.get(&of.flow()).and_then(|flow| flow.flow().session.clone());
            let own = own.and_then(|id| state.snapshot.session(&id).cloned());
            // One that started just before the core stopped.
            let running = || {
                let sessions = &state.snapshot.sessions;
                sessions
                    .iter()
                    .find(|session| session.running() && session.plan.as_ref() == Some(of))
                    .cloned()
            };
            (own.or_else(running), state.plan(&of.plan)?.plan.project)
        };
        match last {
            Some(session) if session.running() => return Ok(session.id),
            Some(session) => return Ok(self.resume_session(&session.id, Size::default())?.id),
            None => {}
        }
        let project = self.store.project(project)?;
        let folders = self.state().folders(of, &project)?;
        let first = folders.own.first().map(|(alias, _)| alias);
        let folder = project.folders.iter().find(|folder| Some(&folder.alias) == first);
        let folder = folder.context("the project has no such folder")?.id;
        let session = self.open_session(NewSession {
            project,
            folder,
            cwd: folders.cwd()?,
            kind: SessionKind::Claude,
            name: Some(of.flow()),
            plan: Some(of.clone()),
            args: vec![],
            size: Size::default(),
        })?;
        Ok(session.id)
    }

    /// How the session of a stage has to be started, every time.
    pub(crate) fn stage_args(&self, state: &State, of: &PlanRef) -> Vec<String> {
        let Some(run) = self.stage_run(state, of) else { return vec![] };
        let mode = Some(run.permission_mode).filter(|mode| !mode.is_empty());
        let args =
            [("--model", run.agent.model), ("--effort", run.agent.effort), ("--permission-mode", mode)];
        args.into_iter().filter_map(|(name, value)| Some([name.to_owned(), value?])).flatten().collect()
    }

    fn tell_agent(
        self: &Arc<Self>,
        id: &str,
        at: u64,
        flow: &FlowState,
        of: &PlanRef,
        choice: AgentChoice,
        message: &Message,
    ) -> Result<()> {
        let brief = self.with_ready(message, &self.whole_wording(flow, of, message)?)?;
        let title = {
            let state = self.state();
            let plan = &state.plan(&of.plan)?.plan;
            let spec = of.stage.as_ref().and_then(|stage| plan.spec.stage(stage));
            match spec {
                Some(stage) if stage.title.is_empty() => stage.id.clone(),
                Some(stage) => stage.title.clone(),
                None => plan.label().to_owned(),
            }
        };
        let agent = self.start_worker(flow, "implement", &title, brief, choice, Arc::default())?.id;
        let mine = self.step_at(id, at, |flow, _| {
            flow.machine.flow_mut().agent = Some(agent.clone());
            flow.machine.prompted("The message is its brief.")
        });
        if !mine {
            self.stop_agents(&[agent]);
            return Ok(());
        }
        match self.wait_agent(&agent)? {
            // It is told to go on when the core is back.
            AgentStatus::Interrupted => {}
            AgentStatus::Failed { error } => {
                let mut state = self.state();
                if revision(&state, id) == Some(at) {
                    self.fail_stage(&mut state, of, &error);
                    drop(state);
                    self.stop_stage(id, at, &error);
                }
            }
            AgentStatus::Stopped => self.stop_stage(id, at, "Its agent was stopped."),
            _ => {
                self.step_at(id, at, |flow, config| {
                    if flow.machine.is_ready() {
                        flow.nudged = false;
                        return flow.machine.turn_ended(true, config);
                    }
                    if !std::mem::replace(&mut flow.nudged, true) {
                        // Most of the time it only forgot to say it.
                        return flow.machine.resume(vec![], config);
                    }
                    flow.machine.stopped("Its agent ended twice without saying that it finished.");
                    vec![]
                });
            }
        }
        Ok(())
    }

    /// A stage that did not only stop: something is wrong.
    fn fail_stage(self: &Arc<Self>, state: &mut State, of: &PlanRef, error: &str) {
        if let Some(stage) = &of.stage {
            let checks =
                state.flows.get(&of.flow()).map(|flow| flow.flow().checks.clone()).unwrap_or_default();
            self.change_plan_or_log(state, &of.plan, |plan| {
                if let Some(spec) = plan.plan.stage_mut(stage) {
                    spec.checks = checks;
                }
                plan::failed(&mut plan.plan, stage, StageStatus::Failed, error, now());
            });
        }
    }

    /// A message for somebody who knows nothing of the work yet.
    fn whole_wording(&self, flow: &FlowState, of: &PlanRef, message: &Message) -> Result<String> {
        let prompts = self.prompts();
        let prompt = self.stage_prompt(flow, of)?;
        let summary = flow.flow().summary.clone().unwrap_or_default();
        match message {
            Message::Task(_) => Ok(prompt),
            Message::Continue => {
                let site = self.site(flow)?.committing().unguarded();
                let look = self.look(&site, flow, &BTreeMap::new());
                let files = look.repos.iter().flat_map(|repo| {
                    repo.files.iter().map(|file| format!("- {}", repo.root.join(&file.path).display()))
                });
                let files = files.collect::<Vec<_>>().join("\n");
                let variables = [("changes", &*files), ("summary", &summary), ("prompt", &prompt)];
                prompts.render("plan.resume", &variables)
            }
            Message::Fix { .. } | Message::Reject(_) | Message::Decide => {
                let text = self.wording(message)?;
                prompts.render("plan.fix", &[("text", &text), ("summary", &summary), ("prompt", &prompt)])
            }
        }
    }

    /// The acceptance criteria of a stage, numbered; empty for the end of a plan.
    pub(crate) fn criteria(&self, of: &PlanRef) -> String {
        let Some(stage) = of.stage.as_deref() else { return String::new() };
        let spec = self.state().plan(&of.plan).ok().and_then(|plan| plan.plan.spec.stage(stage).cloned());
        spec.map(|spec| plan::numbered(&spec)).unwrap_or_default()
    }

    fn stage_prompt(&self, flow: &FlowState, of: &PlanRef) -> Result<String> {
        let project = self.store.project(flow.flow().project)?;
        let folders = self.state().folders(of, &project)?;
        let variables = [
            ("prompt", flow.machine.request()),
            ("folders", super::Folders::list(&folders.own)),
            ("others", super::Folders::list(&folders.others)),
            ("tests_by", self.tests_by(flow.flow()).to_owned()),
            ("criteria", self.criteria(of)),
        ];
        let variables: Vec<_> = variables.iter().map(|(name, text)| (*name, text.as_str())).collect();
        self.prompts().render("plan.stage", &variables)
    }

    // What happens.

    /// Keeps the plan up to date with the flow of a stage: it goes on when
    /// whoever does it goes on, whatever the user did for that.
    pub(crate) fn follow_flow(self: &Arc<Self>, state: &mut State, id: &str) {
        let Some(flow) = state.flows.get(id).map(FlowState::flow) else { return };
        let Some(of) = flow.plan.clone() else { return };
        let stopped = flow.stage == Stage::Stopped;
        let reason =
            flow.reason.clone().unwrap_or_else(|| "It ended without saying that it finished.".into());
        let (session, agent) = (flow.session.clone(), flow.agent.clone());
        let Some(id) = of.stage else {
            return self.follow_end(state, &of.plan, stopped, &reason, agent);
        };
        self.change_plan_or_log(state, &of.plan, |plan| {
            let plan = &mut plan.plan;
            let Some(status) = plan.stage(&id).map(|stage| stage.status) else { return };
            let ended =
                matches!(status, StageStatus::Interrupted | StageStatus::Failed | StageStatus::Cancelled);
            if stopped && status == StageStatus::Running {
                plan::failed(plan, &id, StageStatus::Interrupted, &reason, now());
            } else if !stopped && ended && plan.status == PlanStatus::Running {
                let back = plan::retry(plan, &id, now()).and_then(|()| plan::begin(plan, &id, now()));
                if let Err(e) = back {
                    log!("the stage {id} of {}: {e:#}", plan.id);
                }
                plan::running(plan, &id);
            }
            if let Some(stage) = plan.stage_mut(&id) {
                stage.session = session.or(stage.session.take());
                stage.agent = agent.or(stage.agent.take());
            }
        });
    }

    /// Whether the plan of a flow is stopped: nothing of it goes on, whatever
    /// its sessions do.
    pub(crate) fn is_paused(&self, state: &State, id: &str) -> bool {
        let of = state.flows.get(id).and_then(|flow| flow.flow().plan.as_ref());
        let plan = of.and_then(|of| state.plans.get(&of.plan));
        plan.is_some_and(|plan| !matches!(plan.plan.status, PlanStatus::Running | PlanStatus::Closing))
    }

    /// After a restart, with its session back if it was there.
    pub(super) fn resume_stage(self: &Arc<Self>, of: &PlanRef) {
        let id = of.flow();
        let mut state = self.state();
        if !state.flows.contains_key(&id) {
            return self.fail_stage(&mut state, of, "What it was doing was lost: try it again.");
        }
        self.step_or_log(&mut state, &id, |flow, config| flow.machine.resume(flow.commits(), config));
        // It may have stopped just before the core did.
        self.follow_flow(&mut state, &id);
    }

    /// The user does not want the work of a stage. A checkpoint has nobody to
    /// correct it.
    pub(crate) fn reject_stage(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        revision: u64,
        feedback: &str,
    ) -> Result<()> {
        let flow = state.flows.get(id).context("there is no such stage at work")?;
        flow.machine.check_approval(revision)?;
        let of = flow.flow().plan.clone().context("it is not part of a plan")?;
        let kind = self.stage_run(state, &of).map(|run| run.kind);
        if kind != Some(StageKind::Checkpoint) {
            return self.step(state, id, |flow, _| flow.machine.reject(revision, feedback));
        }
        let feedback = feedback.trim();
        let reason = if feedback.is_empty() { "You rejected it." } else { feedback };
        self.fail_stage(state, &of, reason);
        self.step(state, id, |flow, _| flow.machine.pause(reason))
    }

    /// Everything of a stage is committed.
    pub(crate) fn stage_done(self: &Arc<Self>, id: &str, at: u64) {
        let Some(flow) = self.state().flows.get(id).cloned() else { return };
        let Some(of) = flow.flow().plan.clone() else { return };
        let Some(stage) = of.stage.clone() else { return self.tests_done(&of.plan, id, at) };
        let repos = match self.stage_result(&of) {
            Ok(repos) => repos,
            Err(e) => {
                let error = format!("Its commits could not be read: {e:#}");
                self.fail_stage(&mut self.state(), &of, &error);
                return;
            }
        };
        let mut state = self.state();
        if state.closing || revision(&state, id) != Some(at) {
            return;
        }
        let commits = state.config(&flow).is_ok_and(|config| config.commit);
        let checks = state.flows.get(id).map(|flow| flow.flow().checks.clone()).unwrap_or_default();
        let saved = self.change_plan(&mut state, &of.plan, |plan| {
            if let Some(stage) = plan.plan.stage_mut(&stage) {
                stage.repos = repos;
                stage.checks = checks;
                if !commits {
                    stage.warnings.push("Its changes are not committed: they stay in its worktrees.".into());
                }
            }
            plan::done(&mut plan.plan, &stage, now());
            Ok(())
        });
        if let Err(e) = saved.and_then(|()| self.close_flow(&mut state, id, "done")) {
            log!("the flow {id}: {e:#}");
            return;
        }
        drop(state);
        // Its conversation is over, and its directory will be gone.
        self.end_sessions(&of);
    }

    fn stage_result(&self, of: &PlanRef) -> Result<Vec<StageRepo>> {
        let git = self.git();
        let mut repos = self.state().stage(of).context("the plan has no such stage")?.repos.clone();
        for repo in &mut repos {
            repo.tip = git.head(&repo.worktree)?;
            repo.commits = match &repo.tip {
                Some(tip) => git.commits(&repo.root, repo.start.as_deref(), tip)?,
                None => Vec::<CommitInfo>::new(),
            };
        }
        Ok(repos)
    }

    pub(super) fn end_sessions(self: &Arc<Self>, of: &PlanRef) {
        let state = self.state();
        let sessions = state.snapshot.sessions.iter();
        let sessions = sessions.filter(|session| session.running() && session.plan.as_ref() == Some(of));
        let sessions: Vec<_> = sessions.map(|session| session.id.clone()).collect();
        drop(state);
        for session in sessions {
            // It fails if it has just ended.
            let _ = self.kill_session(&session);
        }
    }

    /// Stops all that works for a stage, which is not active any more.
    pub(super) fn halt_stage(self: &Arc<Self>, of: &PlanRef, reason: &str) {
        let id = of.flow();
        let agents = {
            let mut state = self.state();
            let agents = busy_agents(&state, of);
            if state.flows.contains_key(&id)
                && let Err(e) = self.step(&mut state, &id, |flow, _| flow.machine.pause(reason))
            {
                log!("the flow {id}: {e:#}");
            }
            agents
        };
        self.stop_agents(&agents);
        self.end_sessions(of);
    }

    /// Gives a stage that runs to whoever the plan says now, with what is done.
    pub(super) fn hand_over(self: &Arc<Self>, of: &PlanRef) -> Result<()> {
        let id = of.flow();
        let agents = {
            let mut state = self.state();
            if !state.flows.contains_key(&id) {
                // Its worktrees are not ready: nobody has it yet.
                return Ok(());
            }
            let agents = busy_agents(&state, of);
            self.step(&mut state, &id, |flow, _| {
                let actions = flow.machine.pause("Somebody else is about to go on with it.")?;
                let own = flow.machine.flow_mut();
                (own.session, own.agent) = (None, None);
                (flow.told, flow.nudged) = (None, false);
                Ok(actions)
            })?;
            agents
        };
        self.stop_agents(&agents);
        self.end_sessions(of);
        self.wait_sessions(of);
        self.step(&mut self.state(), &id, |flow, config| Ok(flow.machine.go_on(None, config)))
    }

    /// Waits until no session of a stage is left, if they end at all.
    pub(super) fn wait_sessions(&self, of: &PlanRef) {
        let end = Instant::now() + SESSION_END_TIME;
        let mut state = self.state();
        while state.snapshot.sessions.iter().any(|s| s.running() && s.plan.as_ref() == Some(of)) {
            if state.closing || self.changed.wait_until(&mut state, end).timed_out() {
                return;
            }
        }
    }

    /// What a stage changed out of the folders that it was given.
    pub(crate) fn warn_outside(self: &Arc<Self>, flow: &FlowState, changed: &[bc_proto::RepoChanges]) {
        let Some(of) = flow.flow().plan.as_ref().filter(|of| of.stage.is_some()) else { return };
        let Ok(project) = self.store.project(flow.flow().project) else { return };
        let mut state = self.state();
        let is_task = self.stage_run(&state, of).is_some_and(|run| run.kind == StageKind::Task);
        let Ok(folders) = state.folders(of, &project) else { return };
        if !is_task {
            return;
        }
        let outside = changed.iter().flat_map(|repo| {
            let files = repo.files.iter().map(|file| (repo.root.join(&file.path), file));
            let own = &folders.own;
            files
                .filter(move |(path, _)| !own.iter().any(|(_, folder)| path.starts_with(folder)))
                .map(|(_, file)| format!("{}/{}", repo.name, file.path))
        });
        let outside: Vec<_> = outside.collect();
        if !outside.is_empty() {
            self.warn(&mut state, of, &format!("It changed files out of its folders: {}.", named(&outside)));
        }
    }

    /// Something that the user should know about a stage, once.
    pub(crate) fn warn(self: &Arc<Self>, state: &mut State, of: &PlanRef, text: &str) {
        let Some(stage) = &of.stage else { return };
        self.change_plan_or_log(state, &of.plan, |plan| {
            if let Some(stage) = plan.plan.stage_mut(stage)
                && !stage.warnings.iter().any(|known| known == text)
            {
                stage.warnings.push(text.to_owned());
            }
        });
    }
}

/// Some names, and how many more there are.
pub(crate) fn named(files: &[String]) -> String {
    let more = files.len().saturating_sub(NAMED);
    let shown = files[..files.len() - more].join(", ");
    if more > 0 { format!("{shown} and {more} more") } else { shown }
}

fn is_preparing(state: &State, of: &PlanRef, attempt: u32) -> bool {
    state.stage(of).is_some_and(|stage| stage.status == StageStatus::Preparing && stage.attempt == attempt)
}

/// Who works on a stage or on the end of a plan.
pub(super) fn busy_agents(state: &State, of: &PlanRef) -> Vec<String> {
    let mut agents = vec![];
    if let Some(flow) = state.flows.get(&of.flow()) {
        agents = working_agents(flow);
        agents.extend(flow.flow().agent.clone());
    }
    let merge = state.plans.get(&of.plan).and_then(|plan| plan.merges.get(&of.flow()));
    agents.extend(merge.and_then(|merge| merge.agent.clone()));
    agents.retain(|agent| state.work.contains_key(agent));
    agents
}
