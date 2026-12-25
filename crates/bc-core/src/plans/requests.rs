//! What clients ask about plans.

use std::collections::BTreeSet;
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use bc_agents::CLAUDE;
use bc_domain::plan::{self, Place};
use bc_domain::waits;
use bc_proto::{
    Agent, AgentChoice, Change, ChangedFile, CheckAgents, FinishKind, Origin, Plan, PlanCheck, PlanRef,
    PlanRepo, PlanSettings, PlanSource, PlanSpec, PlanStatus, Project, Reply, RepoChanges, Stage,
    StageCriteria, StageRepo, StageSpec, StageStatus, StageSwitch, StepKind, now,
};

use crate::Core;
use crate::core::State;
use crate::git::{Base, Git, collide};

use super::finish::describe;
use super::stage::busy_agents;
use super::{PlanState, key, places};

/// Everybody that a plan names.
fn choices(spec: &PlanSpec) -> Vec<(String, &AgentChoice)> {
    let CheckAgents { review, tests } = &spec.check_agents;
    let mut choices = vec![
        ("defaults".to_owned(), &spec.defaults.agent),
        ("check_agents.review".to_owned(), review),
        ("check_agents.tests".to_owned(), tests),
        ("conflict_agent".to_owned(), &spec.conflict_agent),
    ];
    let steps = spec.defaults.checks.iter().flatten().flatten();
    choices.extend(steps.map(|step| (format!("defaults: {}", step.name), &step.choice)));
    for stage in &spec.stages {
        choices.push((format!("stage {}", stage.id), &stage.options.agent));
        let steps = stage.options.checks.iter().flatten().flatten();
        choices.extend(steps.map(|step| (format!("stage {}: {}", stage.id, step.name), &step.choice)));
    }
    choices
}

/// The repositories that a plan needs, as it begins.
struct Start<'a> {
    git: Git,
    spec: &'a PlanSpec,
    /// The branch of the pull request, the same everywhere.
    pr: Option<String>,
}

impl Start<'_> {
    fn repo(&self, repo: &plan::PlaceRepo) -> Result<PlanRepo> {
        let (git, spec, root) = (&self.git, self.spec, repo.root.as_path());
        let start = spec.base.as_deref().unwrap_or("HEAD");
        let base = git.commit_id(root, start)?.with_context(|| match &spec.base {
            Some(base) => format!("there is no commit or branch {base}"),
            None => "it has no commits yet: make the first one".to_owned(),
        })?;
        let (mut target, mut pr_base) = (None, None);
        if spec.has(FinishKind::Merge) {
            let of_base =
                spec.base.as_ref().filter(|base| git.tip(root, base).is_ok_and(|tip| tip.is_some()));
            let branch = match of_base {
                Some(base) => Some(base.clone()),
                None => git.branch(root)?,
            };
            if self.pr.is_some() {
                target = self.pr.clone();
                pr_base = spec.merge.pr_base.clone().or(branch);
                ensure!(
                    pr_base.is_some(),
                    "no branch is checked out: say in merge.pr_base where the PR goes"
                );
            } else {
                ensure!(branch.is_some(), "no branch is checked out, so there is none to merge into");
                target = branch;
            }
        }
        Ok(PlanRepo {
            root: root.to_owned(),
            name: repo.name.clone(),
            base: Some(base),
            target,
            pr_base,
            from: None,
            worktree: None,
            result: None,
            commits: vec![],
            integrated: false,
            pushed: false,
            pr: None,
            problem: None,
        })
    }
}

/// The repositories that the stages change, each one once.
fn declared<'a>(spec: &PlanSpec, places: &'a [Place]) -> Vec<&'a plan::PlaceRepo> {
    let mut repos: Vec<&plan::PlaceRepo> = vec![];
    for place in places {
        let Some(repo) = &place.repo else { continue };
        let known = repos.iter().any(|other| other.root == repo.root);
        let is_declared = |stage: &StageSpec| {
            plan::declared_repos(spec, &stage.id, places).iter().any(|r| r.root == repo.root)
        };
        if !known && spec.stages.iter().any(is_declared) {
            repos.push(repo);
        }
    }
    repos
}

impl Core {
    // Before it starts.

    fn read_plan(&self, origin: &Origin, source: PlanSource) -> Result<(String, PlanSpec, Project)> {
        let (text, files) = self.plan_text(origin, source)?;
        let spec = plan::parse(&text, &files)?;
        let project = self.store.project(self.caller(origin)?.project)?;
        self.check_spec(&spec, &project)?;
        Ok((text, spec, project))
    }

    /// What can only be known with the project.
    fn check_spec(&self, spec: &PlanSpec, project: &Project) -> Result<()> {
        plan::check_places(spec, &places(project))?;
        let registry = self.registry()?;
        for (place, choice) in choices(spec) {
            let backend = choice.backend.as_deref().unwrap_or(CLAUDE);
            registry.check(backend, choice.effort.as_deref()).context(place)?;
        }
        if project.config.guard
            && let Some((place, trace)) = plan::traces(spec).first()
        {
            bail!("{place}: {}", describe(trace));
        }
        Ok(())
    }

    /// The repositories of a plan as they are now. The ones that are `known`
    /// stay as they were.
    fn plan_repos(
        &self,
        id: &str,
        spec: &PlanSpec,
        project: &Project,
        known: &[PlanRepo],
    ) -> Result<Vec<PlanRepo>> {
        let places = places(project);
        let repos = declared(spec, &places);
        let pr = match known.iter().find_map(|repo| repo.target.clone()) {
            Some(known) if spec.has(FinishKind::Pr) => Some(known),
            _ if spec.has(FinishKind::Pr) => Some(self.free_branch(id, spec, &repos)?),
            _ => None,
        };
        let start = Start { git: self.git(), spec, pr };
        let repos = repos.into_iter().map(|repo| match known.iter().find(|other| other.root == repo.root) {
            Some(known) => Ok(known.clone()),
            None => start.repo(repo).with_context(|| repo.name.clone()),
        });
        repos.collect()
    }

    /// A branch for the pull request that no repository has.
    fn free_branch(&self, id: &str, spec: &PlanSpec, repos: &[&plan::PlaceRepo]) -> Result<String> {
        let wanted = plan::pr_branch(spec);
        let mut taken: BTreeSet<String> = plan::stage_branches(id, spec).into_iter().collect();
        for repo in repos {
            taken.extend(self.git().branches(&repo.root).with_context(|| repo.name.clone())?);
        }
        let targets = {
            let state = self.state();
            let others = state.plans.values().map(|plan| &plan.plan);
            let others = others.filter(|plan| plan.id != id && plan.status != PlanStatus::Done);
            others
                .flat_map(|plan| plan.repos.iter().filter_map(|repo| repo.target.clone()))
                .collect::<Vec<_>>()
        };
        taken.extend(targets);
        let is_free = |branch: &String| !taken.iter().any(|other| collide(branch, other));
        if spec.merge.branch.is_some() {
            ensure!(is_free(&wanted), "merge.branch: there is already a branch {wanted}, or one in its way");
            return Ok(wanted);
        }
        plan::ids(&wanted).find(is_free).context("there is no free name for the branch")
    }

    pub(crate) fn check_plan(&self, origin: &Origin, source: PlanSource) -> Result<PlanCheck> {
        let (_, spec, project) = self.read_plan(origin, source)?;
        // It could not start.
        self.plan_repos(&spec.name, &spec, &project, &[])?;
        Ok(PlanCheck {
            waves: plan::waves(&spec)?,
            order: plan::merge_order(&spec),
            notices: plan::notices(&spec, &places(&project)),
            spec,
        })
    }

    pub(crate) fn submit_plan(
        self: &Arc<Self>,
        origin: &Origin,
        source: PlanSource,
        start: bool,
    ) -> Result<Plan> {
        self.not_an_agent(origin)?;
        let (text, spec, project) = self.read_plan(origin, source)?;
        // Two at once would choose the same id.
        let Some(_alone) = self.alone("submit") else { bail!("the core is stopping") };
        let old = {
            let state = self.state();
            let plans = state.plans.values().map(|plan| &plan.plan);
            let mut plans = plans.filter(|plan| plan.project == project.id && plan.spec.name == spec.name);
            plans.find(|plan| plan.status == PlanStatus::Draft).map(|plan| plan.id.clone())
        };
        let id = match old {
            Some(id) => id,
            None => self.free_plan_id(&spec, &project)?,
        };
        let repos = self.plan_repos(&id, &spec, &project, &[])?;
        let plan = plan::create(id.clone(), project.id, spec, repos, now());
        let mut state = self.state();
        let new = PlanState::new(plan.clone());
        self.store.add_plan(&id, project.id, &text, &serde_json::to_value(&new)?)?;
        state.plans.insert(id.clone(), new);
        self.publish(&mut state, Change::Plan(Box::new(plan.clone())));
        drop(state);
        if !start {
            return Ok(plan);
        }
        self.start_plan(origin, &id, None)?;
        Ok(self.state().plan(&id)?.plan.clone())
    }

    /// One whose branches no repository has, not even left by another plan.
    fn free_plan_id(&self, spec: &PlanSpec, project: &Project) -> Result<String> {
        let mut taken = vec![];
        for repo in declared(spec, &places(project)) {
            taken.extend(self.git().branches(&repo.root).with_context(|| repo.name.clone())?);
        }
        let state = self.state();
        let is_free = |id: &String| {
            let mine = plan::stage_branches(id, spec);
            // Its files are of that plan, whatever the case of the names is.
            !state.plans.keys().any(|other| other.eq_ignore_ascii_case(id))
                && !self.trees(id).exists()
                && !mine.iter().any(|branch| taken.iter().any(|other| collide(branch, other)))
        };
        plan::ids(&spec.name).find(is_free).context("there is no free name for the plan")
    }

    /// With a `mark`, only if the plan is the one that the user was shown.
    pub(crate) fn start_plan(self: &Arc<Self>, origin: &Origin, id: &str, mark: Option<u64>) -> Result<()> {
        self.not_an_agent(origin)?;
        let plan = self.state().plan(id)?.plan.clone();
        let project = self.store.project(plan.project)?;
        let first = plan.status == PlanStatus::Draft;
        // The user may have gone on working since it was submitted.
        let repos = if first { self.plan_repos(id, &plan.spec, &project, &[])? } else { plan.repos.clone() };
        if first {
            self.check_spec(&plan.spec, &project)?;
        }
        self.change_plan(&mut self.state(), id, |state| {
            is_shown(&state.plan, mark)?;
            plan::start(&mut state.plan, now())?;
            if first {
                state.plan.repos = repos;
            }
            Ok(())
        })
    }

    // While it runs.

    pub(crate) fn cancel_plan(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        stage: Option<&str>,
    ) -> Result<()> {
        self.not_an_agent(origin)?;
        let stopped = {
            let mut state = self.state();
            let committing = |stage: &str| {
                let flow = state.flows.get(&PlanRef::stage(id, stage).flow());
                flow.is_some_and(|flow| flow.flow().stage == Stage::Committing)
            };
            let plan = &state.plan(id)?.plan;
            let mut stages = plan.stages.iter().filter(|other| stage.is_none_or(|stage| stage == other.id));
            if let Some(stage) = stages.find(|stage| stage.status.active() && committing(&stage.id)) {
                bail!("the work of {} is being committed: wait a moment", stage.id);
            }
            self.change_plan(&mut state, id, |plan| {
                let active = plan::cancel(&mut plan.plan, stage, now())?;
                for stage in &active {
                    plan::failed(&mut plan.plan, stage, StageStatus::Cancelled, "", now());
                }
                Ok(active)
            })?
        };
        for stage in stopped {
            self.halt_stage(&PlanRef::stage(id, &stage), "You stopped it.");
        }
        Ok(())
    }

    /// With a `mark`, only if what failed is what the user was shown.
    pub(crate) fn retry_plan(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        stage: Option<&str>,
        mark: Option<u64>,
    ) -> Result<()> {
        self.not_an_agent(origin)?;
        let mut state = self.state();
        is_shown(&state.plan(id)?.plan, mark)?;
        match stage {
            Some(stage) => self.change_plan(&mut state, id, |plan| plan::retry(&mut plan.plan, stage, now())),
            None => {
                self.change_plan(&mut state, id, |plan| plan::retry_end(&mut plan.plan))?;
                self.spawn_finish(id);
                Ok(())
            }
        }
    }

    /// Changes what a plan says. That may take a while, so if it changed
    /// meanwhile it is done again.
    fn edit(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        change: impl Fn(&mut Plan, &[Place]) -> Result<()>,
    ) -> Result<Plan> {
        self.not_an_agent(origin)?;
        loop {
            let old = self.state().plan(id)?.plan.clone();
            let project = self.store.project(old.project)?;
            let mut new = old.clone();
            change(&mut new, &places(&project))?;
            self.check_spec(&new.spec, &project)?;
            let same_end = old.spec.has(FinishKind::Pr) == new.spec.has(FinishKind::Pr)
                && old.spec.has(FinishKind::Merge) == new.spec.has(FinishKind::Merge)
                && old.spec.merge == new.spec.merge;
            // Another end needs other branches, but the stages start where they did.
            let known = if same_end { old.repos.as_slice() } else { &[] };
            let mut repos = self.plan_repos(id, &new.spec, &project, known)?;
            for repo in &mut repos {
                if let Some(old) = old.repos.iter().find(|old| old.root == repo.root) {
                    repo.base.clone_from(&old.base);
                }
            }
            // A stage that is done, or half done, may have used one that is not declared now.
            let used = |repo: &&PlanRepo| {
                let mut stages = old.stages.iter().flat_map(|stage| &stage.repos);
                stages.any(|used| used.root == repo.root)
            };
            let gone = old.repos.iter().filter(used);
            let gone: Vec<_> =
                gone.filter(|repo| !repos.iter().any(|new| new.root == repo.root)).cloned().collect();
            repos.extend(gone);
            new.repos = repos;
            let mut state = self.state();
            if state.plan(id)?.plan != old {
                continue;
            }
            self.change_plan(&mut state, id, |plan| {
                plan.plan = new;
                Ok(())
            })?;
            return Ok(state.plan(id)?.plan.clone());
        }
    }

    pub(crate) fn edit_stage(self: &Arc<Self>, origin: &Origin, id: &str, stage: &StageSpec) -> Result<Plan> {
        self.edit(origin, id, |plan, places| plan::edit_stage(plan, stage.clone(), places))
    }

    pub(crate) fn set_criteria(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        stages: &[StageCriteria],
    ) -> Result<Plan> {
        self.edit(origin, id, |plan, _| plan::set_criteria(plan, stages.to_vec()))
    }

    pub(crate) fn edit_plan(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        settings: &PlanSettings,
    ) -> Result<Plan> {
        self.edit(origin, id, |plan, places| plan::edit_settings(plan, settings.clone(), places))
    }

    pub(crate) fn set_check_agent(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        kind: StepKind,
        choice: &AgentChoice,
        everywhere: bool,
    ) -> Result<Plan> {
        self.edit(origin, id, |plan, _| plan::set_check_agent(plan, kind, choice.clone(), everywhere))
    }

    pub(crate) fn switch_stage(
        self: &Arc<Self>,
        origin: &Origin,
        id: &str,
        stage: &str,
        to: &StageSwitch,
    ) -> Result<()> {
        let of = PlanRef::stage(id, stage);
        {
            let state = self.state();
            let flow = state.flows.get(&of.flow()).map(|flow| flow.flow().stage);
            ensure!(flow != Some(Stage::Committing), "its work is being committed: wait a moment");
        }
        let run = |core: &Self| core.stage_run(&core.state(), &of).map(|run| (run.executor, run.agent));
        let before = run(self);
        self.edit(origin, id, |plan, _| plan::switch_stage(plan, stage, to))?;
        let runs = self.state().stage(&of).is_some_and(|stage| stage.status == StageStatus::Running);
        if runs && run(self) != before {
            self.hand_over(&of)?;
        }
        Ok(())
    }

    // What there is to see.

    pub(crate) fn plan_agents(&self, id: &str, stage: Option<&str>) -> Result<Vec<Agent>> {
        self.state().plan(id)?;
        let mut agents = self.store.plan_agents(id, stage)?;
        let state = self.state();
        for agent in &mut agents {
            // With what it is doing.
            if let Some(shown) = state.snapshot.agent(&agent.id) {
                agent.clone_from(shown);
            }
        }
        Ok(agents)
    }

    fn stage_repos(&self, id: &str, stage: &str) -> Result<Vec<StageRepo>> {
        let state = self.state();
        let stage = state.plan(id)?.plan.stage(stage);
        Ok(stage.with_context(|| format!("{id} has no stage {stage:?}"))?.repos.clone())
    }

    pub(crate) fn stage_changes(&self, id: &str, stage: &str) -> Result<Reply> {
        let (mut changes, mut problems) = (vec![], vec![]);
        let repos = self.stage_repos(id, stage)?;
        for repo in &repos {
            match self.repo_changes(repo) {
                Ok(Some(repo)) => changes.push(repo),
                Ok(None) => {}
                Err(e) => problems.push(format!("{}: {e:#}", repo.name)),
            }
        }
        let problem = Some(problems.join("; ")).filter(|problem| !problem.is_empty());
        Ok(Reply::Changes { many: repos.len() > 1, repos: changes, problem })
    }

    fn repo_changes(&self, repo: &StageRepo) -> Result<Option<RepoChanges>> {
        let git = self.git();
        let Some(since) = &repo.since else { return Ok(None) };
        let (files, more_files): (Vec<ChangedFile>, usize) = match &repo.tip {
            Some(tip) => git.files(&repo.root, since, tip)?,
            None => git.changes_since(&repo.worktree, Some(since))?.files(&Base::default()),
        };
        if files.is_empty() {
            return Ok(None);
        }
        Ok(Some(RepoChanges {
            root: repo.worktree.clone(),
            name: repo.name.clone(),
            branch: None,
            message: String::new(),
            files,
            more_files,
            made: repo.commits.iter().map(|commit| commit.title.clone()).collect(),
            traces: vec![],
            commit: repo.tip.clone(),
        }))
    }

    pub(crate) fn stage_diff(&self, id: &str, stage: &str, repo: &str, path: Option<&str>) -> Result<String> {
        let repos = self.stage_repos(id, stage)?;
        let repo = repos.iter().find(|other| other.name == repo);
        let repo = repo.context("the stage does not have that repository")?;
        let since = repo.since.as_deref().context("the stage has not started there")?;
        match &repo.tip {
            Some(tip) => self.git().patch(&repo.root, since, tip, path),
            None => self.git().changes_since(&repo.worktree, Some(since))?.patch(path),
        }
    }

    /// Whether something of the plans would be cut if the core ended now.
    pub(crate) fn plans_at_work(state: &State) -> bool {
        state.plans.values().any(|plan| {
            let id = &plan.plan.id;
            let preparing = |stage: &bc_proto::PlanStage| stage.status == StageStatus::Preparing;
            let end = PlanRef { plan: id.clone(), stage: None };
            let asks = state.flows.get(&key(&end)).is_some_and(|flow| flow.flow().stage == Stage::Approval);
            plan.plan.status == PlanStatus::Running && plan.plan.stages.iter().any(preparing)
                || plan.plan.status == PlanStatus::Closing && plan.plan.active() && !asks
                || !busy_agents(state, &end).is_empty()
        })
    }
}

fn is_shown(plan: &Plan, mark: Option<u64>) -> Result<()> {
    let same = mark.is_none_or(|mark| waits::plan::mark(plan) == mark);
    ensure!(same, "\"{}\" changed since you saw it: look at it again", plan.label());
    Ok(())
}
