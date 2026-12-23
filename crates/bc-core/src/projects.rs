use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use bc_proto::{Change, FolderId, NewFolder, Project, ProjectId};
use bc_store::FolderSpec;

use crate::Core;

/// The repository a directory is in: the closest one with a `.git`, which is
/// a file in worktrees and submodules.
pub(crate) fn repo_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_owned)
}

fn spec(folder: NewFolder) -> Result<FolderSpec> {
    let path = Core::canonical(&folder.path)?;
    Ok(FolderSpec { repo: repo_root(&path), alias: folder.alias, path })
}

impl Core {
    pub(crate) fn create_project(&self, name: &str, folders: Vec<NewFolder>) -> Result<Project> {
        let folders = folders.into_iter().map(spec).collect::<Result<Vec<_>>>()?;
        let mut state = self.state();
        let project = self.store.create_project(name, &folders)?;
        Ok(self.publish_project(&mut state, project))
    }

    pub(crate) fn rename_project(&self, id: ProjectId, name: &str) -> Result<Project> {
        let mut state = self.state();
        let project = self.store.rename_project(id, name)?;
        Ok(self.publish_project(&mut state, project))
    }

    pub(crate) fn delete_project(&self, id: ProjectId) -> Result<()> {
        let mut state = self.state();
        let running = state.snapshot.sessions.iter().filter(|s| s.project == id && s.running()).count();
        ensure!(running == 0, "the project has {running} running session(s): end them first");
        let working = state.snapshot.agents.iter().filter(|a| a.project == id && a.active()).count();
        ensure!(working == 0, "the project has {working} agent(s) at work: stop them first");
        self.store.delete_project(id)?;
        let sessions = &state.snapshot.sessions;
        let gone: Vec<_> = sessions.iter().filter(|s| s.project == id).map(|s| s.id.clone()).collect();
        for session in gone {
            state.processes.remove(&session);
            state.flows.remove(&session);
        }
        self.publish(&mut state, Change::ProjectRemoved(id));
        Ok(())
    }

    pub(crate) fn add_folder(&self, project: ProjectId, folder: NewFolder) -> Result<Project> {
        let folder = spec(folder)?;
        let mut state = self.state();
        let project = self.store.add_folder(project, &folder)?;
        Ok(self.publish_project(&mut state, project))
    }

    pub(crate) fn update_folder(&self, id: FolderId, alias: Option<&str>, primary: bool) -> Result<Project> {
        let mut state = self.state();
        let project = self.store.update_folder(id, alias, primary)?;
        Ok(self.publish_project(&mut state, project))
    }

    pub(crate) fn remove_folder(&self, id: FolderId) -> Result<Project> {
        let mut state = self.state();
        let project = self.store.remove_folder(id)?;
        // Its sessions went with it.
        let sessions = &state.snapshot.sessions;
        let gone: Vec<_> = sessions.iter().filter(|s| s.folder == id).map(|s| s.id.clone()).collect();
        for session in gone {
            self.forget_session(&mut state, &session);
        }
        Ok(self.publish_project(&mut state, project))
    }

    pub(crate) fn resolve(&self, dir: &Path, project: Option<&str>) -> Result<(Project, FolderId)> {
        self.store.resolve(&Self::canonical(dir)?, project)
    }
}

#[cfg(test)]
mod tests {
    use super::repo_root;

    #[test]
    fn finds_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(repo_root(&sub), None);
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        assert_eq!(repo_root(&sub).as_deref(), Some(dir.path()));
        std::fs::write(dir.path().join("a/.git"), "gitdir: x").unwrap();
        assert_eq!(repo_root(&sub), Some(dir.path().join("a")));
    }
}
