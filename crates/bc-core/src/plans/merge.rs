//! Puts the work of a stage into a worktree of ours. Somebody else solves the
//! conflicts, and we check it and commit.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use bc_agents::Role;
use bc_proto::{AgentStatus, FinishKind, PlanRef};
use serde::{Deserialize, Serialize};

use crate::Core;
use crate::core::State;
use crate::git::{Conflict, Merged};

use super::key;

/// Agents that try to solve the same conflicts. Then the user does it.
const TRIES: u32 = 3;

/// A merge that waits for somebody to solve its conflicts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Merge {
    worktree: PathBuf,
    commit: String,
    message: String,
    conflicts: Vec<Conflict>,
    /// The ones that the last agent left.
    left: Vec<String>,
    tries: u32,
    /// Who solves them.
    pub agent: Option<String>,
}

/// Something that is brought into a worktree.
pub(super) struct Work<'a> {
    pub of: &'a PlanRef,
    pub root: &'a Path,
    pub worktree: &'a Path,
    pub commit: &'a str,
    /// What it does: the merge is called after it.
    pub title: &'a str,
}

impl Core {
    /// Whether somebody was solving conflicts there when the core stopped.
    pub(super) fn is_merging(&self, of: &PlanRef, worktree: &Path) -> bool {
        let state = self.state();
        let merge = state.plans.get(&of.plan).and_then(|plan| plan.merges.get(&key(of)));
        merge.is_some_and(|merge| merge.worktree == worktree)
    }

    /// Merges a commit, which may take as long as the user takes to answer.
    /// False if nobody needs it any more.
    pub(super) fn bring(self: &Arc<Self>, work: &Work, needed: &dyn Fn(&State) -> bool) -> Result<bool> {
        let git = self.git();
        let Work { of, root, worktree, commit, title } = *work;
        loop {
            if !needed(&self.state()) {
                return Ok(false);
            }
            let saved = {
                let state = self.state();
                let merge = state.plan(&of.plan)?.merges.get(&key(of)).cloned();
                merge.filter(|merge| merge.worktree == worktree && merge.commit == commit)
            };
            let head = git.head(worktree)?.context("the worktree has no commits")?;
            if git.is_ancestor(root, commit, &head)? {
                if saved.is_some() {
                    // Not the one of something else, that comes later.
                    self.set_merge(of, None)?;
                }
                return Ok(true);
            }
            if let Some(merge) = saved {
                if git.merging(worktree)?.as_deref() == Some(commit) {
                    if !self.solve(of, &merge, title, needed)? {
                        return Ok(false);
                    }
                    continue;
                }
                // Somebody undid it.
                self.set_merge(of, None)?;
            }
            git.reset(worktree)?;
            if git.is_ancestor(root, &head, commit)? {
                git.forward(worktree, commit)?;
                continue;
            }
            // One that puts others together is not called twice so.
            let message = format!("Merge {}", title.strip_prefix("Merge ").unwrap_or(title));
            match git.merge(worktree, commit, &message)? {
                Merged::Done | Merged::Nothing => {}
                Merged::Conflicts(conflicts) => {
                    let merge = Merge {
                        worktree: worktree.to_owned(),
                        commit: commit.to_owned(),
                        message,
                        conflicts,
                        left: vec![],
                        tries: 0,
                        agent: None,
                    };
                    self.set_merge(of, Some(merge))?;
                }
            }
        }
    }

    fn set_merge(self: &Arc<Self>, of: &PlanRef, merge: Option<Merge>) -> Result<()> {
        let agent = merge.as_ref().and_then(|merge| merge.agent.clone());
        self.change_plan(&mut self.state(), &of.plan, |plan| {
            match (&of.stage, agent) {
                (Some(stage), Some(agent)) => {
                    if let Some(stage) = plan.plan.stage_mut(stage) {
                        stage.agent = Some(agent);
                    }
                }
                (None, agent) => {
                    let step = plan.plan.finish.iter_mut().find(|step| step.kind == FinishKind::Merge);
                    if let Some(step) = step {
                        step.agent = agent;
                    }
                }
                _ => {}
            }
            match merge {
                Some(merge) => drop(plan.merges.insert(key(of), merge)),
                None => drop(plan.merges.remove(&key(of))),
            }
            Ok(())
        })
    }

    /// Has an agent solve the conflicts once, and commits if it did. False if
    /// nobody needs it any more.
    fn solve(
        self: &Arc<Self>,
        of: &PlanRef,
        merge: &Merge,
        title: &str,
        needed: &dyn Fn(&State) -> bool,
    ) -> Result<bool> {
        let git = self.git();
        // The user may have done it, and an agent that ended without us too.
        let left = git.unsolved(&merge.worktree, &merge.conflicts)?;
        if left.is_empty() {
            git.finish_merge(&merge.worktree, &merge.message)?;
            return Ok(true);
        }
        if merge.tries >= TRIES {
            // The next time that the user tries, there are agents again.
            self.set_merge(of, Some(Merge { tries: 0, agent: None, ..merge.clone() }))?;
            bail!(
                "nobody solved the conflicts of \"{title}\" in {}: solve them there ({}), and try again",
                merge.worktree.display(),
                left.join(", ")
            );
        }
        let (spec, prompt) = {
            let state = self.state();
            let spec = state.plan(&of.plan)?.plan.spec.clone();
            let prompt = self.stage_run(&state, of).map(|run| run.prompt).unwrap_or_default();
            (spec, prompt)
        };
        let list =
            |files: &[String]| files.iter().map(|file| format!("- {file}")).collect::<Vec<_>>().join("\n");
        let files: Vec<_> = merge.conflicts.iter().map(|conflict| conflict.path.clone()).collect();
        let brief = self.prompts().render(
            "plan.conflict",
            &[
                ("title", title),
                ("files", &list(&files)),
                ("left", &list(&merge.left)),
                ("instructions", &spec.merge.instructions),
                ("prompt", &prompt),
            ],
        )?;
        let role = Role::find("merge").context("there is no role merge")?;
        let (name, cwd) = (format!("Conflicts of {title}"), Some(merge.worktree.clone()));
        let new = self.stage_agent(of, role, name, brief, spec.conflict_agent, cwd)?;
        let agent = self.launch_agent(new)?.id;
        self.set_merge(of, Some(Merge { agent: Some(agent.clone()), ..merge.clone() }))?;
        if !needed(&self.state()) {
            self.stop_agents(&[agent]);
            return Ok(false);
        }
        let status = self.wait_agent(&agent)?;
        if !needed(&self.state()) {
            return Ok(false);
        }
        match status {
            // The core is stopping.
            AgentStatus::Interrupted => return Ok(false),
            AgentStatus::Failed { error } => bail!("the agent that solved the conflicts failed: {error}"),
            AgentStatus::Stopped => bail!("the agent that solved the conflicts was stopped"),
            _ => {}
        }
        ensure!(
            git.merging(&merge.worktree)?.as_deref() == Some(&*merge.commit),
            "the merge of \"{title}\" is gone from {}: somebody ended it",
            merge.worktree.display()
        );
        let left = git.unsolved(&merge.worktree, &merge.conflicts)?;
        self.set_merge(of, Some(Merge { left, tries: merge.tries + 1, agent: None, ..merge.clone() }))?;
        Ok(true)
    }
}
