//! The end of a plan. We do it, not an agent: in every repository the stages
//! are put together apart from the user's branches, and those only move when
//! all the repositories are fine.
//!
//! Each step can be repeated: after a restart it finds what it had done.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use bc_domain::plan;
use bc_domain::{Machine, guard};
use bc_proto::{
    AgentId, FinishKind, Plan, PlanRef, PlanRepo, PlanStatus, Stage, StepState, Trace, TracePlace, now,
};

use crate::core::State;
use crate::flow::{FlowState, OLD_GIT_TIME, revision};
use crate::git::{Base, PullRequest};
use crate::{Core, log};

use super::merge::Work;
use super::stage::{Done, latest};

/// What a step came to.
enum Went {
    Done(Option<String>),
    /// The branches of the user moved: from the merge again.
    Again,
    /// Somebody works on it, or the core is stopping.
    Waits,
}

fn end_of(plan: &str) -> PlanRef {
    PlanRef { plan: plan.to_owned(), stage: None }
}

/// The repositories where the stages did something.
fn changed(plan: &Plan) -> impl Iterator<Item = &PlanRepo> {
    plan.repos.iter().filter(|repo| repo.result.is_some())
}

/// How to call a trace of ours, for the user.
pub(super) fn describe(Trace { place, text }: &Trace) -> String {
    let place = match place {
        TracePlace::Message => "a commit message",
        TracePlace::Branch => "the name of the branch",
        TracePlace::File(path) => path,
    };
    format!("\"{text}\" in {place} tells that better-code or an AI was there")
}

impl Core {
    /// Goes on with the end of a plan.
    pub(super) fn spawn_finish(self: &Arc<Self>, plan: &str) {
        let of = end_of(plan);
        self.spawn(&of.flow(), move |core, id| {
            let Some(_alone) = core.alone(id) else { return };
            core.finish(&of);
        });
    }

    fn finish(self: &Arc<Self>, of: &PlanRef) {
        loop {
            let kind = {
                let mut state = self.state();
                let next = state.plans.get(&of.plan).and_then(|plan| plan::next_step(&plan.plan));
                let Some(kind) = next.filter(|_| !state.closing) else { return };
                self.set_step(&mut state, &of.plan, kind, StepState::Running, None);
                kind
            };
            let went = match kind {
                FinishKind::Merge => self.merge_stages(of),
                FinishKind::Tests => self.run_tests(of),
                FinishKind::Integrate => self.integrate(of),
                FinishKind::Push => self.push(of),
                FinishKind::Pr => self.open_prs(of),
                FinishKind::Clean => self.clean_at_the_end(of),
                // Each stage did it.
                FinishKind::Commit => Ok(Went::Done(None)),
            };
            let mut state = self.state();
            if state.closing {
                return;
            }
            match went {
                Ok(Went::Done(detail)) => {
                    self.set_step(&mut state, &of.plan, kind, StepState::Done, detail);
                }
                Ok(Went::Again) => {
                    self.change_plan_or_log(&mut state, &of.plan, |plan| plan::merge_again(&mut plan.plan));
                }
                Ok(Went::Waits) => return,
                Err(e) => {
                    let detail = Some(format!("{e:#}"));
                    return self.set_step(&mut state, &of.plan, kind, StepState::Failed, detail);
                }
            }
        }
    }

    fn set_step(
        self: &Arc<Self>,
        state: &mut State,
        plan: &str,
        kind: FinishKind,
        step: StepState,
        detail: Option<String>,
    ) {
        self.change_plan_or_log(state, plan, |plan| plan::step(&mut plan.plan, kind, step, detail, now()));
    }

    fn save_plan_repo(
        self: &Arc<Self>,
        of: &PlanRef,
        root: &std::path::Path,
        change: impl FnOnce(&mut PlanRepo),
    ) -> Result<()> {
        self.change_plan(&mut self.state(), &of.plan, |plan| {
            let repo = plan.plan.repos.iter_mut().find(|repo| repo.root == root);
            change(repo.context("the plan does not have that repository")?);
            Ok(())
        })
    }

    /// Does something in each repository, and says in which ones it went
    /// wrong. Only then it fails.
    fn in_each(
        self: &Arc<Self>,
        of: &PlanRef,
        repos: &[PlanRepo],
        mut what: impl FnMut(&PlanRepo) -> Result<()>,
    ) -> Result<()> {
        let mut wrong = vec![];
        for repo in repos {
            let problem = what(repo).err().map(|e| format!("{e:#}"));
            if let Some(problem) = &problem {
                wrong.push(format!("{}: {problem}", repo.name));
            }
            if problem != repo.problem {
                self.save_plan_repo(of, &repo.root, |repo| repo.problem = problem)?;
            }
        }
        ensure!(wrong.is_empty(), "{}", wrong.join("; "));
        Ok(())
    }

    // The merge.

    fn merge_stages(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        let plan = self.state().plan(&of.plan)?.plan.clone();
        let mut together = 0;
        for repo in &plan.repos {
            match self.merge_repo(of, &plan, repo) {
                Ok(true) => together += 1,
                Ok(false) if self.is_ending(of) => {}
                Ok(false) => return Ok(Went::Waits),
                Err(e) => {
                    let problem = format!("{e:#}");
                    self.save_plan_repo(of, &repo.root, |repo| repo.problem = Some(problem))?;
                    return Err(e.context(repo.name.clone()));
                }
            }
        }
        Ok(Went::Done((together == 0).then(|| "The stages changed nothing.".into())))
    }

    fn is_ending(&self, of: &PlanRef) -> bool {
        let state = self.state();
        let closing = |plan: &super::PlanState| plan.plan.status == PlanStatus::Closing;
        !state.closing && state.plans.get(&of.plan).is_some_and(closing)
    }

    /// Puts the stages together in a repository. False if there is nothing to,
    /// or it is not the time any more.
    fn merge_repo(self: &Arc<Self>, of: &PlanRef, plan: &Plan, repo: &PlanRepo) -> Result<bool> {
        let git = self.git();
        let root = repo.root.as_path();
        let Some(base) = &repo.base else { return Ok(false) };
        let order = plan::merge_order(&plan.spec);
        let stages = order.iter().filter_map(|id| plan.stage(id));
        let done: Vec<_> = stages
            .filter_map(|stage| Done::of(stage.repos.iter().find(|other| other.root == root)?, base))
            .collect();
        if done.is_empty() {
            return Ok(false);
        }
        let done = latest(&git, root, done)?;
        let target = repo.target.as_deref().context("it is not known which branch gets the work")?;
        let from = git.tip(root, target)?;
        let start = from.clone().unwrap_or_else(|| base.clone());
        let path = self.tree(of, &repo.name);
        // One from before a restart, or that somebody corrected.
        let same = repo.worktree.as_ref() == Some(&path) && repo.from == from && git.head(&path).is_ok();
        let merging = same && path.is_dir() && self.is_merging(of, &path);
        if !same || !path.is_dir() {
            self.save_plan_repo(of, root, |repo| {
                (repo.worktree, repo.from, repo.result) = (Some(path.clone()), from.clone(), None);
            })?;
            git.add_detached(root, &path, &start)?;
        } else if !merging && git.reset(&path).is_err() {
            git.add_detached(root, &path, &start)?;
        }
        for done in &done {
            let title = done.title(&git, root)?;
            let work = Work { of, root, worktree: &path, commit: &done.tip, title: &title };
            let needed = |state: &State| {
                let closing = |plan: &super::PlanState| plan.plan.status == PlanStatus::Closing;
                !state.closing && state.plans.get(&of.plan).is_some_and(closing)
            };
            if !self.bring(&work, &needed)? {
                return Ok(false);
            }
        }
        self.save_result(of, repo, &start)?;
        Ok(true)
    }

    fn save_result(self: &Arc<Self>, of: &PlanRef, repo: &PlanRepo, start: &str) -> Result<()> {
        let git = self.git();
        let path = self.tree(of, &repo.name);
        let result = git.head(&path)?.context("the worktree has no commits")?;
        let commits = git.commits(&repo.root, Some(start), &result)?;
        self.save_plan_repo(of, &repo.root, |repo| {
            (repo.result, repo.commits, repo.problem) = (Some(result), commits, None);
        })
    }

    // The tests, which are the flow of the end.

    fn run_tests(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        let plan = self.state().plan(&of.plan)?.plan.clone();
        let repos: Vec<_> = changed(&plan).collect();
        if repos.is_empty() {
            return Ok(Went::Done(Some("There was nothing to test.".into())));
        }
        let id = of.flow();
        if self.state().flows.contains_key(&id) {
            let mut state = self.state();
            self.step(&mut state, &id, |flow, config| {
                flow.nudged = false;
                Ok(match flow.flow().stage {
                    Stage::Stopped => flow.machine.go_on(None, config),
                    _ => flow.machine.resume(flow.commits(), config),
                })
            })?;
            return Ok(Went::Waits);
        }
        let about = self.about(&plan, plan::merge_order(&plan.spec), &plan.spec.description)?;
        let base = |repo: &&PlanRepo| {
            let path = repo.worktree.clone()?;
            Some((path, Base { head: repo.result.clone(), changed: BTreeMap::new() }))
        };
        let bases: BTreeMap<PathBuf, Base> = repos.iter().filter_map(base).collect();
        let mut state = self.state();
        if state.closing {
            return Ok(Went::Waits);
        }
        let config = {
            let project = state.snapshot.project(plan.project).context("the project was removed")?;
            state.plan_config(of, &project.config)?
        };
        let settled = state.plan(&of.plan)?.settled.clone();
        let (machine, actions) = Machine::checkpoint(of.clone(), plan.project, about, &config, settled);
        self.begin(&mut state, FlowState::new(machine, bases), None)?;
        self.perform(&state, &id, actions);
        Ok(Went::Waits)
    }

    /// The tests pass, or the user said that they are fine.
    pub(super) fn tests_done(self: &Arc<Self>, plan: &str, id: &str, at: u64) {
        let of = end_of(plan);
        let saved = || -> Result<()> {
            let plan = self.state().plan(plan)?.plan.clone();
            for repo in changed(&plan) {
                let start = repo.from.as_ref().or(repo.base.as_ref()).context("it has no start")?;
                // With what it took for them to pass.
                self.save_result(&of, repo, start)?;
            }
            Ok(())
        };
        let saved = saved();
        let mut state = self.state();
        if state.closing || revision(&state, id) != Some(at) {
            return;
        }
        let (step, detail) = match saved {
            Ok(()) => (StepState::Done, None),
            Err(e) => (StepState::Failed, Some(format!("{e:#}"))),
        };
        self.set_step(&mut state, plan, FinishKind::Tests, step, detail);
        if let Err(e) = self.close_flow(&mut state, id, "done") {
            log!("the flow {id}: {e:#}");
        }
        drop(state);
        self.spawn_finish(plan);
    }

    /// Keeps the step of the tests up to date with their flow.
    pub(super) fn follow_end(
        self: &Arc<Self>,
        state: &mut State,
        plan: &str,
        stopped: bool,
        reason: &str,
        agent: Option<AgentId>,
    ) {
        self.change_plan_or_log(state, plan, |plan| {
            let plan = &mut plan.plan;
            let step = plan.finish.iter_mut().find(|step| step.kind == FinishKind::Tests);
            let Some(step) = step.filter(|step| step.state != StepState::Done) else { return };
            step.agent = agent;
            let (state, detail) = if stopped {
                (StepState::Failed, Some(reason.to_owned()))
            } else {
                (StepState::Running, None)
            };
            plan::step(plan, FinishKind::Tests, state, detail, now());
        });
    }

    // The user's branches.

    /// What would tell that better-code was there, between two commits.
    fn guard_range(&self, plan: &Plan, repo: &PlanRepo, to: &str) -> Result<()> {
        let guarded = self.store.project(plan.project)?.config.guard;
        let Some(from) = repo.from.as_ref().or(repo.base.as_ref()).filter(|_| guarded) else { return Ok(()) };
        let git = self.git();
        let mut traces = vec![];
        for message in git.messages(&repo.root, Some(from), to)? {
            traces.extend(guard::in_message(&message));
        }
        if repo.from.is_none() {
            // The others already had their names.
            traces.extend(repo.target.iter().flat_map(|branch| guard::in_branch(branch)));
        }
        traces.extend(git.traces(&repo.root, from, to)?);
        if let Some(trace) = traces.first() {
            bail!("{}", describe(trace));
        }
        Ok(())
    }

    /// All the branches get the work, or none does.
    fn integrate(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        // Nobody commits there meanwhile.
        let _one_at_a_time = self.committing.lock();
        let git = self.git();
        let (plan, moving) = {
            let state = self.state();
            let plan = state.plan(&of.plan)?;
            (plan.plan.clone(), plan.moving)
        };
        let repos: Vec<_> = changed(&plan).cloned().collect();
        if repos.is_empty() {
            return Ok(Went::Done(None));
        }
        fn both(repo: &PlanRepo) -> Result<(&str, &str)> {
            let target = repo.target.as_deref().context("it is not known which branch gets the work")?;
            Ok((target, repo.result.as_deref().context("the stages were not put together")?))
        }
        if !moving {
            for repo in &repos {
                if git.tip(&repo.root, both(repo)?.0)? != repo.from {
                    return Ok(Went::Again);
                }
            }
            self.in_each(of, &repos, |repo| {
                let (target, result) = both(repo)?;
                self.guard_range(&plan, repo, result)?;
                if let Some(why) = git.in_the_way(&repo.root, target, result)? {
                    bail!(
                        "{target} cannot move without losing changes of yours. Commit them or put them away, \
                         and try again: {why}"
                    );
                }
                Ok(())
            })?;
            self.change_plan(&mut self.state(), &of.plan, |plan| {
                plan.moving = true;
                Ok(())
            })?;
        }
        let mut failed = None;
        for repo in &repos {
            let (target, result) = both(repo)?;
            let moved = || -> Result<()> {
                if let Some(checkout) = git.checkout(&repo.root, target)? {
                    // Maybe one that an earlier core started.
                    git.wait_unlocked(&checkout, OLD_GIT_TIME)?;
                }
                git.advance(&repo.root, target, repo.from.as_deref(), result)
            };
            if let Err(e) = moved() {
                failed = Some((repo, format!("{target} did not move: {e:#}")));
                break;
            }
        }
        if let Some((culprit, problem)) = failed {
            let mut stuck = vec![];
            for repo in &repos {
                let (target, result) = both(repo)?;
                if let Err(e) = git.take_back(&repo.root, target, repo.from.as_deref(), result) {
                    stuck.push(format!(
                        "{}: {target} already has the work and cannot go back: {e:#}",
                        repo.name
                    ));
                }
            }
            self.change_plan(&mut self.state(), &of.plan, |plan| {
                plan.moving = false;
                let repo = plan.plan.repos.iter_mut().find(|repo| repo.root == culprit.root);
                if let Some(repo) = repo {
                    repo.problem = Some(problem.clone());
                }
                Ok(())
            })?;
            let stuck = stuck.iter().map(|stuck| format!("; {stuck}")).collect::<String>();
            bail!("{}: {problem}{stuck}", culprit.name);
        }
        self.change_plan(&mut self.state(), &of.plan, |plan| {
            plan.moving = false;
            for repo in plan.plan.repos.iter_mut().filter(|repo| repo.result.is_some()) {
                repo.integrated = true;
            }
            Ok(())
        })?;
        Ok(Went::Done(None))
    }

    // What leaves this computer.

    fn push(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        let git = self.git();
        let plan = self.state().plan(&of.plan)?.plan.clone();
        let repos: Vec<_> = plan.repos.iter().filter(|repo| repo.integrated).cloned().collect();
        self.in_each(of, &repos, |repo| {
            if repo.pushed {
                return Ok(());
            }
            let target = repo.target.as_deref().context("it is not known which branch to push")?;
            let tip = git.tip(&repo.root, target)?.with_context(|| format!("the branch {target} is gone"))?;
            self.guard_range(&plan, repo, &tip)?;
            let remote = git.remote(&repo.root, target, repo.pr_base.as_deref())?;
            git.push(&repo.root, &remote, target)?;
            self.save_plan_repo(of, &repo.root, |repo| repo.pushed = true)
        })?;
        Ok(Went::Done(None))
    }

    fn open_prs(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        let git = self.git();
        let plan = self.state().plan(&of.plan)?.plan.clone();
        let guarded = self.store.project(plan.project)?.config.guard;
        let title = plan::pr_title(&plan.spec);
        let repos: Vec<_> = plan.repos.iter().filter(|repo| repo.integrated).cloned().collect();
        self.in_each(of, &repos, |repo| {
            if repo.pr.is_some() {
                return Ok(());
            }
            let branch = repo.target.as_deref().context("it is not known which branch it is of")?;
            let base = repo.pr_base.as_deref().context("it is not known where it goes")?;
            let tip = git.tip(&repo.root, branch)?.with_context(|| format!("the branch {branch} is gone"))?;
            self.guard_range(&plan, repo, &tip)?;
            // What it does, without how the stages were put together.
            let commits = repo.commits.iter().filter(|commit| !commit.title.starts_with("Merge "));
            let list = || commits.map(|commit| format!("- {}\n", commit.title)).collect::<String>();
            let body = plan.spec.merge.pr_body.clone().unwrap_or_else(list);
            if guarded {
                let traces = [&title, &body].into_iter().flat_map(|text| guard::in_message(text));
                if let Some(trace) = traces.into_iter().next() {
                    bail!("\"{}\" in the pull request tells that better-code or an AI was there", trace.text);
                }
            }
            let new = PullRequest { branch, base, title: &title, body: &body };
            let url = git.open_pull_request(&repo.root, &new)?;
            self.save_plan_repo(of, &repo.root, |repo| repo.pr = Some(url))
        })?;
        Ok(Went::Done(None))
    }

    fn clean_at_the_end(self: &Arc<Self>, of: &PlanRef) -> Result<Went> {
        let kept = self.clean(&of.plan, false)?.kept;
        let names: Vec<_> = kept.iter().map(|kept| format!("{} ({})", kept.branch, kept.repo)).collect();
        let detail = format!("Some work is nowhere else, so it stays: {}", names.join(", "));
        Ok(Went::Done((!names.is_empty()).then_some(detail)))
    }
}
