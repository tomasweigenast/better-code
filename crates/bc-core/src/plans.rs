//! Plans: what `bc_domain::plan` decides happens here, with git, agents and
//! sessions. A stage is a [flow](crate::flow) in worktrees of its own.
//!
//! A plan is saved before anything is done about it. Its work runs on threads,
//! one at a time for each stage, that look again at the plan before each step.

mod clean;
mod criteria;
mod finish;
mod guard;
mod merge;
mod requests;
mod sources;
mod stage;

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use bc_domain::Settled;
use bc_domain::plan::{self, Place, PlaceRepo, StageRun};
use bc_proto::{
    Change, MessagesBy, Plan, PlanId, PlanRef, PlanStage, PlanStatus, Project, ProjectConfig, StageStatus,
    Step, StepKind, now,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::core::State;
use crate::flow::{FlowState, Site};
use crate::git::{Repo, repos};
use crate::projects::repo_root;
use crate::{Core, log};

use merge::Merge;

/// In the directory of the worktrees of a plan, where its stages are put
/// together. No stage can be called so.
const END: &str = "_end";

/// A plan, and what clients don't see of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct PlanState {
    pub plan: Plan,
    /// The conflicts that are being solved, by who waits for that: see [`key`].
    #[serde(default)]
    merges: BTreeMap<String, Merge>,
    /// The user's branches are moving: all of them have to, or none.
    #[serde(default)]
    moving: bool,
    /// The risks that the user answered in the stages and the end of the plan.
    #[serde(default)]
    pub settled: Vec<Settled>,
}

impl PlanState {
    fn new(plan: Plan) -> Self {
        Self { plan, merges: BTreeMap::new(), moving: false, settled: vec![] }
    }
}

/// The folders of the project as somebody who works for a plan sees them.
#[derive(Debug, Default)]
pub(crate) struct Folders {
    /// The ones that it can change, in its worktrees.
    pub own: Vec<(String, PathBuf)>,
    /// In a worktree if there is one, or else where the user has them.
    pub others: Vec<(String, PathBuf)>,
}

impl Folders {
    fn list(folders: &[(String, PathBuf)]) -> String {
        let lines = folders.iter().map(|(alias, path)| format!("- {alias}: {}", path.display()));
        lines.collect::<Vec<_>>().join("\n")
    }

    fn paths(folders: &[(String, PathBuf)]) -> impl Iterator<Item = PathBuf> {
        folders.iter().map(|(_, path)| path.clone())
    }

    /// Where it starts.
    pub fn cwd(&self) -> Result<PathBuf> {
        let (_, path) = self.own.first().context("it has no folder to work in")?;
        // A folder may not be in that commit yet.
        let there = path.ancestors().find(|path| path.is_dir());
        there.map(Path::to_owned).context("its worktree is gone")
    }

    /// The directories that it needs besides [`Self::cwd`].
    pub fn besides(&self, cwd: &Path) -> Vec<PathBuf> {
        let all = Self::paths(&self.own).chain(Self::paths(&self.others));
        all.filter(|path| !cwd.starts_with(path) && path.is_dir()).collect()
    }
}

/// What nobody else does while it exists. See [`Core::alone`].
pub(super) struct Alone {
    core: Arc<Core>,
    key: String,
}

impl Drop for Alone {
    fn drop(&mut self) {
        self.core.state().busy.remove(&self.key);
        self.core.changed.notify_all();
    }
}

/// The folders of a project now, with their repositories.
pub(super) fn places(project: &Project) -> Vec<Place> {
    let repos = repos(project);
    let place = |folder: &bc_proto::Folder| {
        let root = repo_root(&folder.path);
        let repo = repos.iter().find(|repo| Some(&repo.root) == root.as_ref());
        Place {
            alias: folder.alias.clone(),
            primary: folder.primary,
            path: folder.path.clone(),
            repo: repo.map(|repo| PlaceRepo { root: repo.root.clone(), name: repo.name.clone() }),
        }
    };
    project.folders.iter().map(place).collect()
}

impl State {
    pub fn plan(&self, id: &str) -> Result<&PlanState> {
        self.plans.get(id).with_context(|| format!("there is no plan {id}"))
    }

    fn stage(&self, of: &PlanRef) -> Option<&PlanStage> {
        self.plans.get(&of.plan)?.plan.stage(of.stage.as_deref()?)
    }

    /// The rules that a flow follows.
    pub fn config(&self, flow: &FlowState) -> Result<ProjectConfig> {
        let project = self.snapshot.project(flow.flow().project).context("the project was removed")?;
        match &flow.flow().plan {
            None => Ok(project.config.clone()),
            Some(of) => self.plan_config(of, &project.config),
        }
    }

    fn plan_config(&self, of: &PlanRef, project: &ProjectConfig) -> Result<ProjectConfig> {
        let spec = &self.plan(&of.plan)?.plan.spec;
        if let Some(stage) = &of.stage {
            // The folders have nothing to do with the rules.
            let run = plan::resolve(spec, stage, project, &[]);
            return Ok(run.with_context(|| format!("the plan has no stage {stage}"))?.config(spec, project));
        }
        // At the end there is only somebody who runs the tests, and somebody
        // who corrects what they find.
        let tests = Step { choice: spec.check_agents.tests.clone(), ..Step::new(StepKind::Tests) };
        Ok(ProjectConfig {
            checks: vec![vec![tests]],
            max_rounds: spec.defaults.max_rounds.unwrap_or(project.max_rounds),
            auto_approve: true,
            commit: true,
            clear: false,
            next: false,
            messages: match project.messages {
                // There is none.
                MessagesBy::Session => MessagesBy::Agent,
                by => by,
            },
            ..project.clone()
        })
    }

    /// Where a flow works.
    pub fn site(&self, flow: &FlowState, project: Project) -> Result<Site> {
        match &flow.flow().plan {
            None => Ok(Site::new(project)),
            Some(of) => self.plan_site(of, project),
        }
    }

    pub fn plan_site(&self, of: &PlanRef, project: Project) -> Result<Site> {
        let config = self.plan_config(of, &project.config)?;
        let plan = &self.plan(&of.plan)?.plan;
        let repos = match &of.stage {
            Some(stage) => {
                let stage = plan.stage(stage).context("the plan has no such stage")?;
                let repo = |repo: &bc_proto::StageRepo| Repo {
                    root: repo.worktree.clone(),
                    name: repo.name.clone(),
                    since: repo.since.clone(),
                };
                stage.repos.iter().map(repo).collect()
            }
            None => {
                let repo = |repo: &bc_proto::PlanRepo| {
                    let since = repo.from.clone().or(repo.base.clone());
                    Some(Repo { root: repo.worktree.clone()?, name: repo.name.clone(), since })
                };
                plan.repos.iter().filter_map(repo).collect()
            }
        };
        Ok(Site { project, repos, config })
    }

    /// The folders of who works for a plan.
    pub fn folders(&self, of: &PlanRef, project: &Project) -> Result<Folders> {
        let run = of.stage.as_ref().and_then(|stage| {
            let plan = &self.plans.get(&of.plan)?.plan;
            plan::resolve(&plan.spec, stage, &project.config, &places(project))
        });
        let plan = &self.plan(&of.plan)?.plan;
        let trees: Vec<(&Path, &Path)> = match self.stage(of) {
            Some(stage) => stage.repos.iter().map(|r| (r.root.as_path(), r.worktree.as_path())).collect(),
            None => {
                let trees =
                    plan.repos.iter().filter_map(|r| Some((r.root.as_path(), r.worktree.as_deref()?)));
                trees.collect()
            }
        };
        let mut folders = Folders::default();
        for folder in &project.folders {
            let tree = trees.iter().find_map(|(root, tree)| {
                let of_it = repo_root(&folder.path).as_deref() == Some(root);
                let inside = folder.path.strip_prefix(root).ok().filter(|_| of_it)?;
                // Joining nothing would leave a slash at the end.
                Some(if inside.as_os_str().is_empty() { tree.to_path_buf() } else { tree.join(inside) })
            });
            let declared = run.as_ref().is_none_or(|run| {
                run.folders.is_empty()
                    || run.folders.iter().any(|alias| alias.to_lowercase() == folder.alias.to_lowercase())
            });
            match tree {
                Some(tree) if declared => folders.own.push((folder.alias.clone(), tree)),
                tree => {
                    folders.others.push((folder.alias.clone(), tree.unwrap_or_else(|| folder.path.clone())))
                }
            }
        }
        // One that is inside of its own is not another one.
        let Folders { own, others } = &mut folders;
        others.retain(|(_, path)| !own.iter().any(|(_, own)| path.starts_with(own)));
        if let Some(run) = &run {
            // It starts in the first one that the plan says.
            let place =
                |alias: &str| run.folders.iter().position(|a| a.to_lowercase() == alias.to_lowercase());
            folders.own.sort_by_key(|(alias, _)| place(alias));
        }
        Ok(folders)
    }
}

/// Who does something for a plan: the id of its flow.
fn key(of: &PlanRef) -> String {
    of.flow()
}

impl Core {
    /// Whether a flow is of a plan. The id of a session has no slash.
    pub(crate) fn is_stage(&self, flow: &str) -> bool {
        flow.contains('/')
    }

    /// Where the worktrees of a plan are.
    fn trees(&self, plan: &str) -> PathBuf {
        self.config.home.join("worktrees").join(plan)
    }

    fn tree(&self, of: &PlanRef, repo: &str) -> PathBuf {
        self.trees(&of.plan).join(of.stage.as_deref().unwrap_or(END)).join(repo)
    }

    /// The part of a plan whose worktrees a directory is in.
    pub(crate) fn plan_at(&self, dir: &Path) -> Option<PlanRef> {
        // Any of the two may be behind a link.
        let trees = self.config.home.join("worktrees").canonicalize().ok()?;
        let dir = dir.canonicalize().ok()?;
        let mut names = dir.strip_prefix(trees).ok()?.components().map(|name| match name {
            Component::Normal(name) => name.to_str().map(str::to_owned),
            _ => None,
        });
        let (plan, stage) = (names.next()??, names.next()??);
        let of = PlanRef { plan, stage: Some(stage).filter(|stage| stage != END) };
        let state = self.state();
        let known = &state.plans.get(&of.plan)?.plan;
        of.stage.as_ref().is_none_or(|stage| known.stage(stage).is_some()).then_some(of)
    }

    /// How a stage is done.
    pub(crate) fn stage_run(&self, state: &State, of: &PlanRef) -> Option<StageRun> {
        let plan = &state.plans.get(&of.plan)?.plan;
        let project = state.snapshot.project(plan.project)?;
        plan::resolve(&plan.spec, of.stage.as_ref()?, &project.config, &places(project))
    }

    /// Changes a plan, saves it, and starts what can begin now. If it cannot
    /// be saved, nothing happened.
    pub(crate) fn change_plan<T>(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        change: impl FnOnce(&mut PlanState) -> Result<T>,
    ) -> Result<T> {
        let old = state.plan(id)?;
        let mut new = old.clone();
        let result = change(&mut new)?;
        let mut begun = vec![];
        if !state.closing {
            for stage in plan::ready(&new.plan) {
                plan::begin(&mut new.plan, &stage, now())?;
                begun.push(stage);
            }
        }
        if new == *old {
            return Ok(result);
        }
        let (before, after) = (old.plan.status, new.plan.status);
        self.store.save_plan(id, &serde_json::to_value(&new)?)?;
        let shown = new.plan.clone();
        let visible = old.plan != shown;
        state.plans.insert(id.to_owned(), new);
        if visible {
            self.publish(state, Change::Plan(Box::new(shown.clone())));
        }
        if before != after {
            self.record(shown.project, None, "plan", json!({"plan": id, "status": after}));
        }
        for stage in begun {
            self.spawn_stage(id, &stage, shown.stage(&stage).map_or(0, |stage| stage.attempt));
        }
        if after == PlanStatus::Closing && before != after {
            self.spawn_finish(id);
        }
        Ok(result)
    }

    /// The same for what happens, which nobody waits an answer about.
    fn change_plan_or_log(
        self: &Arc<Self>,
        state: &mut State,
        id: &str,
        change: impl FnOnce(&mut PlanState),
    ) {
        let changed = self.change_plan(state, id, |plan| {
            change(plan);
            Ok(())
        });
        if let Err(e) = changed {
            log!("the plan {id}: {e:#}");
        }
    }

    /// Waits until nobody else works on the same part of a plan: a thread that
    /// is not needed any more may still be there. None if the core is stopping.
    fn alone(self: &Arc<Self>, key: &str) -> Option<Alone> {
        let mut state = self.state();
        loop {
            if state.closing {
                return None;
            }
            if state.busy.insert(key.to_owned()) {
                return Some(Alone { core: Arc::clone(self), key: key.to_owned() });
            }
            self.changed.wait(&mut state);
        }
    }

    /// Goes on with everything after a restart, once the sessions are back.
    pub(crate) fn resume_plans(self: &Arc<Self>) {
        let plans: Vec<Plan> = self.state().plans.values().map(|plan| plan.plan.clone()).collect();
        for plan in plans {
            match plan.status {
                PlanStatus::Closing if plan.failed_step().is_none() => self.spawn_finish(&plan.id),
                PlanStatus::Running => {
                    for stage in &plan.stages {
                        let of = PlanRef::stage(&plan.id, &stage.id);
                        match stage.status {
                            // The core stopped before they ended.
                            StageStatus::Done => self.end_sessions(&of),
                            StageStatus::Preparing => self.spawn_stage(&plan.id, &stage.id, stage.attempt),
                            StageStatus::Running => self.resume_stage(&of),
                            _ => {}
                        }
                    }
                    // What was about to begin.
                    self.change_plan_or_log(&mut self.state(), &plan.id, |_| {});
                }
                _ => {}
            }
        }
    }

    /// The plans that the store has, and which of its flows nobody needs any
    /// more: the core stopped between the end of a stage and the one of its flow.
    pub(crate) fn load_plans(
        store: &bc_store::Store,
        flows: &mut BTreeMap<String, FlowState>,
    ) -> Result<BTreeMap<PlanId, PlanState>> {
        let mut plans = BTreeMap::new();
        for saved in store.plans()? {
            // One that is damaged must not keep the others from working.
            match serde_json::from_value::<PlanState>(saved.state) {
                Ok(plan) => drop(plans.insert(saved.id, plan)),
                Err(e) => log!("the plan {} is damaged: {e}", saved.id),
            }
        }
        let over = |of: &PlanRef| match plans.get(&of.plan) {
            None => true,
            Some(PlanState { plan, .. }) => match &of.stage {
                Some(stage) => plan.stage(stage).is_none_or(|stage| stage.status == StageStatus::Done),
                None => plan.status == PlanStatus::Done,
            },
        };
        let gone = flows.iter().filter(|(_, flow)| flow.flow().plan.as_ref().is_some_and(over));
        for id in gone.map(|(id, _)| id.clone()).collect::<HashSet<_>>() {
            store.delete_flow(&id)?;
            flows.remove(&id);
        }
        Ok(plans)
    }

    /// Only the user, or a session that they talk to, decides about plans.
    fn not_an_agent(&self, origin: &bc_proto::Origin) -> Result<()> {
        ensure!(origin.agent.is_none(), "agents cannot change plans");
        Ok(())
    }
}
