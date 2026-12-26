//! Which folders "Open in editor" offers, and where it is in the menus. Only
//! folders that the snapshot knows are offered: the editor never opens a path
//! that the app did not get from the core.

use std::path::PathBuf;

use bc_proto::{Agent, Flow, Folder, Plan, Session, Snapshot};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{nothing_to_open, open};
use crate::core::Core;
use crate::workspace::Workspace;

/// A folder that can be opened, and what the menu calls it when there are several.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub label: String,
    pub dir: PathBuf,
}

pub fn folder(folder: &Folder) -> Vec<Target> {
    vec![Target { label: folder.alias.clone(), dir: folder.path.clone() }]
}

/// The folder where the session works.
pub fn session_dir(session: &Session) -> Vec<Target> {
    vec![Target { label: session.label().to_owned(), dir: session.cwd.clone() }]
}

/// The folder where the agent works.
pub fn agent_dir(agent: &Agent) -> Vec<Target> {
    vec![Target { label: agent.title.clone(), dir: agent.cwd.clone() }]
}

/// The worktree of each repository of a stage. Empty until the stage starts.
pub fn stage(plan: &Plan, stage: &str) -> Vec<Target> {
    let repos = plan.stage(stage).map(|stage| stage.repos.as_slice()).unwrap_or_default();
    repos.iter().map(|repo| Target { label: repo.name.clone(), dir: repo.worktree.clone() }).collect()
}

/// The folders of a review: the worktrees of its stage, or the folder of its
/// session when it is not part of a plan.
pub fn review(snapshot: &Snapshot, work: &Flow) -> Vec<Target> {
    match &work.plan {
        Some(of) => {
            let plan = snapshot.plan(&of.plan);
            match (plan, of.stage.as_deref()) {
                (Some(plan), Some(id)) => stage(plan, id),
                _ => vec![],
            }
        }
        None => {
            work.session.as_deref().and_then(|id| snapshot.session(id)).map(session_dir).unwrap_or_default()
        }
    }
}

/// The menu items for the targets: one item for one folder, and one for each
/// repository when there are several. Adds no separator.
pub fn items(menu: PopupMenu, targets: &[Target]) -> PopupMenu {
    match targets {
        [] => menu,
        [one] => menu.item(item("Open in editor", one.dir.clone())),
        many => {
            let menu = menu.label("Open in editor");
            many.iter().fold(menu, |menu, target| menu.item(item(target.label.clone(), target.dir.clone())))
        }
    }
}

fn item(label: impl Into<SharedString>, dir: PathBuf) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, window, cx| open(dir.clone(), window, cx))
}

impl Workspace {
    /// The palette's command: the session in front, or else the review in front.
    pub fn open_current_in_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = {
            let core = Core::global(cx);
            let snapshot = &core.read(cx).snapshot;
            match (self.current_session(cx), self.current_review(cx)) {
                (Some(current), _) => session_dir(current),
                (None, Some(work)) => review(snapshot, work),
                (None, None) => vec![],
            }
        };
        match targets.as_slice() {
            [one] => open(one.dir.clone(), window, cx),
            _ => nothing_to_open(window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use bc_proto::{AgentStatus, Flow, PlanRef, PlanStatus, Snapshot, Stage, StageRepo};

    use super::{Target, agent_dir, folder, review, session_dir, stage};
    use crate::model;
    use crate::model::plan::tests::{plan, stage_flow};

    fn repo(name: &str, worktree: &str) -> StageRepo {
        StageRepo {
            root: format!("/repos/{name}").into(),
            name: name.into(),
            worktree: worktree.into(),
            declared: true,
            start: None,
            since: None,
            tip: None,
            commits: vec![],
        }
    }

    #[test]
    fn a_session_opens_the_folder_where_it_works() {
        let mut session = model::tests::session("s1", 1, bc_proto::Activity::Working);
        session.cwd = "/work/api".into();
        assert_eq!(session_dir(&session), [Target { label: "claude".into(), dir: "/work/api".into() }]);
    }

    #[test]
    fn an_agent_opens_its_folder() {
        let mut agent = model::tests::agent("a1", Some("s1"), AgentStatus::Running);
        agent.cwd = "/work/web".into();
        assert_eq!(agent_dir(&agent), [Target { label: agent.title.clone(), dir: "/work/web".into() }]);
    }

    #[test]
    fn a_project_folder_opens_its_path() {
        let project = model::tests::project(1, "shop", &["api"]);
        assert_eq!(folder(&project.folders[0]), [Target { label: "api".into(), dir: "/work/api".into() }]);
    }

    #[test]
    fn a_stage_opens_the_worktree_of_each_repository_with_its_name() {
        let mut plan = plan("p", PlanStatus::Running);
        assert!(stage(&plan, "b").is_empty(), "a stage that has not started has no folder");
        plan.stages[1].repos = vec![repo("api", "/work/.bc/api-b"), repo("web", "/work/.bc/web-b")];
        assert_eq!(
            stage(&plan, "b"),
            [
                Target { label: "api".into(), dir: "/work/.bc/api-b".into() },
                Target { label: "web".into(), dir: "/work/.bc/web-b".into() },
            ]
        );
    }

    #[test]
    fn a_review_of_a_stage_opens_the_stage_and_a_review_of_a_session_its_folder() {
        let mut plan = plan("p", PlanStatus::Running);
        plan.stages[0].repos = vec![repo("api", "/work/.bc/api-a")];
        let snapshot = Snapshot { plans: vec![plan], ..Snapshot::default() };
        let of_stage = Flow { plan: Some(PlanRef::stage("p", "a")), ..stage_flow("p", "a", Stage::Approval) };
        assert_eq!(
            review(&snapshot, &of_stage),
            [Target { label: "api".into(), dir: "/work/.bc/api-a".into() }]
        );

        let mut session = model::tests::session("s1", 1, bc_proto::Activity::Working);
        session.cwd = "/work/api".into();
        let snapshot = Snapshot { sessions: vec![session], ..Snapshot::default() };
        let of_session =
            Flow { session: Some("s1".into()), plan: None, ..stage_flow("p", "a", Stage::Approval) };
        assert_eq!(
            review(&snapshot, &of_session),
            [Target { label: "claude".into(), dir: "/work/api".into() }]
        );
    }

    #[test]
    fn a_review_whose_session_is_gone_offers_nothing() {
        let work = Flow { session: Some("gone".into()), plan: None, ..stage_flow("p", "a", Stage::Approval) };
        assert!(review(&Snapshot::default(), &work).is_empty());
    }
}
