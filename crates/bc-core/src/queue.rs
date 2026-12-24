//! The tasks that wait for a session.

use anyhow::Result;
use bc_proto::{Change, ProjectId, Task, TaskId};

use crate::Core;
use crate::core::State;

impl Core {
    pub(crate) fn add_task(&self, project: ProjectId, text: &str, session: Option<&str>) -> Result<Task> {
        self.change_queue(|| self.store.add_task(project, text, session))
    }

    pub(crate) fn update_task(&self, id: TaskId, text: &str, session: Option<&str>) -> Result<Task> {
        self.change_queue(|| self.store.update_task(id, text, session))
    }

    pub(crate) fn move_task(&self, id: TaskId, to: usize) -> Result<Task> {
        self.change_queue(|| self.store.move_task(id, to))
    }

    pub(crate) fn remove_task(&self, id: TaskId) -> Result<Task> {
        self.change_queue(|| self.store.remove_task(id))
    }

    fn change_queue(&self, change: impl FnOnce() -> Result<Task>) -> Result<Task> {
        let mut state = self.state();
        let task = change()?;
        self.publish_queue(&mut state, task.project)?;
        Ok(task)
    }

    /// Tells the clients about the queue that the store has now.
    pub(crate) fn publish_queue(&self, state: &mut State, project: ProjectId) -> Result<()> {
        let mut tasks = self.store.tasks()?;
        tasks.retain(|task| task.project == project);
        self.publish(state, Change::Queue { project, tasks });
        Ok(())
    }
}
