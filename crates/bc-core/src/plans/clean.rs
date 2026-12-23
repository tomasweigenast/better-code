//! Removes what a plan left in the repositories, but nothing that would be lost.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, ensure};
use bc_domain::plan;
use bc_proto::{
    Change, Cleaned, Kept, Origin, Plan, PlanRef, PlanStatus, ProjectId, Reply, StageRepo, StageStatus,
};

use crate::Core;
use crate::core::State;
use crate::log;

use super::key;

impl Core {
    pub(crate) fn clean_plan(self: &Arc<Self>, origin: &Origin, id: &str, force: bool) -> Result<Cleaned> {
        self.not_an_agent(origin)?;
        self.clean_unused(id, force)
    }

    fn clean_unused(self: &Arc<Self>, id: &str, force: bool) -> Result<Cleaned> {
        {
            let state = self.state();
            let plan = &state.plan(id)?.plan;
            let stage = plan.stages.iter().find(|stage| stage.status.active());
            ensure!(
                plan.status != PlanStatus::Running && stage.is_none() && !plan.active(),
                "\"{}\" is running: cancel it first",
                plan.label()
            );
        }
        let end = PlanRef { plan: id.to_owned(), stage: None };
        let Some(_alone) = self.alone(&key(&end)) else { anyhow::bail!("the core is stopping") };
        self.clean(id, force)
    }

    /// Only when nothing of the plan runs.
    pub(super) fn clean(self: &Arc<Self>, id: &str, force: bool) -> Result<Cleaned> {
        let plan = self.state().plan(id)?.plan.clone();
        for stage in &plan.stages {
            let of = PlanRef::stage(id, &stage.id);
            self.end_sessions(&of);
            self.wait_sessions(&of);
        }
        let mut cleaned = Cleaned::default();
        // The last ones first, which have what the ones before did.
        let order = plan::merge_order(&plan.spec);
        for stage in order.iter().rev().filter_map(|id| plan.stage(id)) {
            for repo in &stage.repos {
                let gone = self.clean_stage_repo(&plan, &stage.branch, repo, force, &mut cleaned)?;
                // Its work is somewhere else. If it did not finish, it starts again.
                if gone && stage.status != StageStatus::Done {
                    self.forget_stage_repo(id, &stage.id, &repo.root)?;
                }
            }
        }
        cleaned.kept.reverse();
        cleaned.lost.reverse();
        self.clean_end(&plan, force, &mut cleaned)?;
        // They fail if something was kept there.
        let trees = self.trees(id);
        for stage in std::fs::read_dir(&trees).into_iter().flatten().flatten() {
            let _ = std::fs::remove_dir(stage.path());
        }
        let _ = std::fs::remove_dir(&trees);
        Ok(cleaned)
    }

    /// Whether nothing of it is left.
    fn clean_stage_repo(
        &self,
        plan: &Plan,
        branch: &str,
        repo: &StageRepo,
        force: bool,
        cleaned: &mut Cleaned,
    ) -> Result<bool> {
        if !repo.root.is_dir() {
            // The user removed the repository, and its branches with it.
            return Ok(true);
        }
        let git = self.git();
        let root = repo.root.as_path();
        let tip = git.tip(root, branch)?;
        let is_there = git.worktrees(root)?.iter().any(|tree| tree.branch.as_deref() == Some(branch));
        let dirty = is_there && repo.worktree.is_dir() && git.is_dirty(&repo.worktree)?;
        // One that only saw the work of others adds nothing to their branches.
        let ours = match repo.tip.is_some() && repo.commits.is_empty() {
            true => vec![branch.to_owned()],
            false => plan.stages.iter().map(|stage| stage.branch.clone()).collect(),
        };
        let lost = match &tip {
            Some(tip) => !git.is_elsewhere(root, tip, &ours)?,
            None => false,
        };
        let kept = Kept {
            repo: repo.name.clone(),
            branch: branch.to_owned(),
            commit: tip.clone(),
            worktree: dirty.then(|| repo.worktree.clone()),
        };
        if dirty && !force {
            cleaned.kept.push(kept);
            return Ok(false);
        }
        git.discard_worktree(root, &repo.worktree)?;
        if lost && !force {
            cleaned.kept.push(kept);
            return Ok(false);
        }
        if tip.is_some() {
            git.delete_branch(root, branch)?;
        }
        if lost || dirty {
            cleaned.lost.push(kept);
        }
        Ok(true)
    }

    /// The worktrees where the stages were put together. What was done there
    /// is only in the user's branches once those moved.
    fn clean_end(self: &Arc<Self>, plan: &Plan, force: bool, cleaned: &mut Cleaned) -> Result<()> {
        let git = self.git();
        for repo in &plan.repos {
            let Some(path) = repo.worktree.as_ref().filter(|path| path.is_dir()) else { continue };
            if repo.root.is_dir() {
                let head = git.head(path)?;
                let lost = match &head {
                    Some(head) => git.is_dirty(path)? || !git.is_elsewhere(&repo.root, head, &[])?,
                    None => false,
                };
                let kept = Kept {
                    repo: repo.name.clone(),
                    branch: repo.target.clone().unwrap_or_default(),
                    commit: head,
                    worktree: Some(path.clone()),
                };
                if lost && !force {
                    cleaned.kept.push(kept);
                    continue;
                }
                if lost {
                    cleaned.lost.push(kept);
                }
            }
            git.discard_worktree(&repo.root, path)?;
        }
        Ok(())
    }

    fn forget_stage_repo(self: &Arc<Self>, id: &str, stage: &str, root: &Path) -> Result<()> {
        let mut state = self.state();
        self.change_plan(&mut state, id, |plan| {
            plan.merges.remove(&key(&PlanRef::stage(id, stage)));
            if let Some(stage) = plan.plan.stage_mut(stage) {
                stage.repos.retain(|repo| repo.root != root);
            }
            Ok(())
        })?;
        let flow = PlanRef::stage(id, stage).flow();
        if state.flows.contains_key(&flow) {
            self.close_flow(&mut state, &flow, "removed")?;
        }
        Ok(())
    }

    pub(crate) fn remove_plan(self: &Arc<Self>, origin: &Origin, id: &str, force: bool) -> Result<Reply> {
        self.not_an_agent(origin)?;
        let cleaned = self.clean_unused(id, force)?;
        if let Some(kept) = cleaned.kept.iter().find_map(|kept| kept.worktree.as_ref()) {
            anyhow::bail!(
                "there is work that nobody committed in {}: commit it, or lose it with --force",
                kept.display()
            );
        }
        let mut state = self.state();
        self.forget_plan(&mut state, id)?;
        Ok(Reply::Cleaned(cleaned))
    }

    /// With its flows and its files, but not what it left in the repositories.
    pub(super) fn forget_plan(&self, state: &mut State, id: &str) -> Result<()> {
        let plan = state.plan(id)?.plan.clone();
        self.store.delete_plan(id)?;
        state.plans.remove(id);
        let of_it = |of: &PlanRef| of.plan == id;
        let flows = state.flows.values().map(|flow| flow.flow());
        let flows = flows.filter(|flow| flow.plan.as_ref().is_some_and(of_it));
        for flow in flows.map(|flow| flow.id.clone()).collect::<Vec<_>>() {
            self.close_flow(state, &flow, "removed")?;
        }
        self.publish(state, Change::PlanRemoved(id.to_owned()));
        // Another one may have been written with the same files.
        let name = &plan.spec.name;
        let shared = state.plans.values().any(|other| {
            other.plan.project == plan.project && (&other.plan.spec.name == name || &other.plan.id == name)
        });
        if !shared && let Err(e) = self.remove_plan_files(plan.project, name) {
            log!("the files of the plan {id}: {e:#}");
        }
        Ok(())
    }

    /// Before a project is removed. Nothing of its plans can be left behind.
    pub(crate) fn plans_in_the_way(&self, state: &State, project: ProjectId) -> Vec<String> {
        let plans = state.plans.values().map(|plan| &plan.plan).filter(|plan| plan.project == project);
        let left = |plan: &&Plan| match plan.status {
            PlanStatus::Draft => false,
            PlanStatus::Done => self.trees(&plan.id).exists(),
            _ => true,
        };
        plans.filter(left).map(|plan| plan.id.clone()).collect()
    }
}
