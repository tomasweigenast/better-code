//! Plans, with git repositories of their own and agents that do what the test
//! says.

mod closing;
mod criteria;
mod restarts;
mod risks;
mod stages;
mod submit;
mod usage;

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use bc_proto::*;

use crate::harness::{Client, Core, WAIT};

/// Every agent waits until the test says that it ended.
const AGENT: &str = r#"(cat; echo) > "$BC_HOME/tmp-$BC_AGENT_ID"; mv "$BC_HOME/tmp-$BC_AGENT_ID" "$BC_HOME/brief-$BC_AGENT_ID"
wait_for "go-$BC_AGENT_ID"; answer done"#;

/// How the plans of the tests begin. Their agents are scripts.
const HEAD: &str = "defaults: {executor: headless, checks: []}\n";

/// A project with two repositories, another folder of the first one and one
/// without git.
struct Work {
    core: Core,
    c: Client,
    project: Project,
    plan: String,
}

fn git(core: &Core, repo: &str, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command.arg("-C").arg(core.path(repo)).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

impl Work {
    fn new() -> Self {
        let core = Core::new();
        core.script("headless", AGENT);
        for repo in ["api", "web"] {
            git(&core, repo, &["init", "-q", "-b", "main"]);
            for (name, value) in [("user.name", "Ana"), ("user.email", "ana@example.com")] {
                git(&core, repo, &["config", name, value]);
            }
            fs::write(core.path(repo).join("old.txt"), "one\ntwo\nthree\n").unwrap();
            fs::write(core.path("api/src/lib.txt"), "lib\n").unwrap();
            git(&core, repo, &["add", "-A"]);
            git(&core, repo, &["commit", "-qm", "first"]);
        }
        fs::create_dir(core.path("docs")).unwrap();
        let folder = |(name, alias): (&str, Option<&str>)| NewFolder {
            path: core.path(name),
            alias: alias.map(str::to_owned),
        };
        let mut c = core.connect();
        let folders = [("api", None), ("web", None), ("api/src", None), ("docs", None)];
        let project = c
            .project(Request::CreateProject { name: "tienda".into(), folders: folders.map(folder).to_vec() });
        Self { core, c, project, plan: String::new() }
    }

    fn config(&mut self, change: impl FnOnce(&mut ProjectConfig)) {
        let mut config = self.project.config.clone();
        change(&mut config);
        let origin = Origin::default();
        self.project = self.c.project(Request::SetConfig { origin, project: self.project.id, config });
    }

    fn origin(&self) -> Origin {
        Origin { directory: self.core.path("api"), ..Origin::default() }
    }

    fn source(text: &str) -> PlanSource {
        let text = if text.contains("defaults:") { text.to_owned() } else { format!("{HEAD}{text}") };
        PlanSource::Text { plan: text, files: Default::default() }
    }

    fn submitting(&self, text: &str, start: bool) -> Request {
        Request::SubmitPlan { origin: self.origin(), source: Self::source(text), start }
    }

    /// The tests of a `Work` are about the last plan that it submitted.
    #[track_caller]
    fn submit(&mut self, text: &str) -> Plan {
        self.plan_reply(self.submitting(text, false))
    }

    #[track_caller]
    fn start(&mut self, text: &str) -> Plan {
        self.plan_reply(self.submitting(text, true))
    }

    #[track_caller]
    fn plan_reply(&mut self, request: Request) -> Plan {
        match self.c.ask(request) {
            Reply::Plan(plan) => {
                self.plan.clone_from(&plan.id);
                *plan
            }
            other => panic!("{other:?}"),
        }
    }

    fn check(&mut self, text: &str) -> Result<PlanCheck, String> {
        let request = Request::CheckPlan { origin: self.origin(), source: Self::source(text) };
        match self.c.ask(request) {
            Reply::PlanCheck(check) => Ok(*check),
            Reply::Error(e) => Err(e),
            other => panic!("{other:?}"),
        }
    }

    fn cancel(&self, stage: Option<&str>) -> Request {
        let (origin, plan) = (self.origin(), self.plan.clone());
        Request::CancelPlan { origin, plan, stage: stage.map(str::to_owned) }
    }

    fn retry(&self, stage: Option<&str>) -> Request {
        let (origin, plan) = (self.origin(), self.plan.clone());
        Request::RetryPlan { origin, plan, stage: stage.map(str::to_owned) }
    }

    fn start_again(&self) -> Request {
        Request::StartPlan { origin: self.origin(), plan: self.plan.clone() }
    }

    fn remove(&self, force: bool) -> Request {
        Request::RemovePlan { origin: self.origin(), plan: self.plan.clone(), force }
    }

    #[track_caller]
    fn clean(&mut self, force: bool) -> Cleaned {
        let request = Request::CleanPlan { origin: self.origin(), plan: self.plan.clone(), force };
        match self.c.ask(request) {
            Reply::Cleaned(cleaned) => cleaned,
            other => panic!("{other:?}"),
        }
    }

    // What there is.

    /// Waits for something, and tells how the plan is if it does not come.
    #[track_caller]
    fn until<T>(&mut self, what: impl Fn(&Snapshot) -> Option<T>) -> T {
        let end = Instant::now() + WAIT;
        loop {
            let snapshot = self.c.snapshot();
            if let Some(found) = what(&snapshot) {
                return found;
            }
            if Instant::now() > end {
                for plan in &snapshot.plans {
                    println!("{} {:?}", plan.id, plan.status);
                    plan.stages.iter().for_each(|stage| println!("  {stage:?}"));
                    plan.finish.iter().for_each(|step| println!("  {step:?}"));
                }
                snapshot.flows.iter().for_each(|flow| println!("{flow:?}"));
                for a in &snapshot.agents {
                    println!("{} {} {:?} {:?}", a.id, a.role, a.plan, a.status);
                }
                panic!("it did not happen");
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn wait(&mut self, what: impl Fn(&Plan) -> bool) -> Plan {
        let id = self.plan.clone();
        self.until(|s| s.plans.iter().find(|plan| plan.id == id && what(plan)).cloned())
    }

    #[track_caller]
    fn stage(&mut self, stage: &str, status: StageStatus) -> PlanStage {
        self.wait(|plan| plan.stage(stage).is_some_and(|stage| stage.status == status))
            .stage(stage)
            .cloned()
            .unwrap()
    }

    #[track_caller]
    fn is_done(&mut self) -> Plan {
        self.wait(|plan| plan.status == PlanStatus::Done)
    }

    /// Waits until the end of the plan fails, and returns why.
    #[track_caller]
    fn fails(&mut self, kind: FinishKind) -> String {
        let plan = self.wait(|plan| plan.failed_step().is_some());
        let step = plan.failed_step().unwrap();
        assert_eq!(step.kind, kind, "{step:?}");
        step.detail.clone().unwrap()
    }

    /// Who works on a stage, or on the end. It has read its brief.
    #[track_caller]
    fn worker(&mut self, stage: &str, role: &str) -> Agent {
        let stage = (stage != "end").then(|| stage.to_owned());
        let of = PlanRef { plan: self.plan.clone(), stage };
        let is_it = |a: &&Agent| a.role == role && a.plan.as_ref() == Some(&of) && a.active();
        let agent = self.until(|s| s.agents.iter().find(is_it).cloned());
        self.brief(&agent);
        agent
    }

    /// The one that comes after another.
    #[track_caller]
    fn next(&mut self, before: &Agent) -> Agent {
        let is_it = |a: &&Agent| {
            a.role == before.role && a.plan == before.plan && a.active() && a.started_at >= before.started_at
        };
        let agent = self.until(|s| s.agents.iter().filter(|a| a.id != before.id).find(is_it).cloned());
        self.brief(&agent);
        agent
    }

    fn brief(&self, agent: &Agent) -> String {
        self.core.read(&format!("brief-{}", agent.id))
    }

    fn ends(&self, agent: &Agent) {
        self.core.touch(&format!("go-{}", agent.id));
    }

    fn by(agent: &Agent) -> Origin {
        Origin { agent: Some(agent.id.clone()), directory: agent.cwd.clone(), ..Origin::default() }
    }

    fn is_ready(&mut self, origin: Origin, summary: &str) {
        let reply = self.c.ask(Request::Ready { origin, summary: summary.into(), review: None });
        assert!(matches!(reply, Reply::Ready { .. }), "{reply:?}");
    }

    fn finishes(&mut self, agent: &Agent, summary: &str) {
        self.is_ready(Self::by(agent), summary);
        self.ends(agent);
    }

    fn tree(&self, stage: &str, path: &str) -> PathBuf {
        self.core.path(&format!("worktrees/{}/{stage}/{path}", self.plan))
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.core.path(path), text).unwrap();
    }

    fn change(&self, stage: &str, files: &[(&str, &str)]) {
        for (path, text) in files {
            fs::write(self.tree(stage, path), text).unwrap();
        }
    }

    /// The agent of a stage changes some files and says that it finished.
    #[track_caller]
    fn does(&mut self, stage: &str, files: &[(&str, &str)]) -> Agent {
        let agent = self.worker(stage, "implement");
        self.change(stage, files);
        self.finishes(&agent, &format!("did {stage}"));
        agent
    }

    /// A check ends.
    #[track_caller]
    fn checks(&mut self, stage: &str, role: &str, fine: bool) {
        let agent = self.worker(stage, role);
        let kind = if fine { NoteKind::ResultOk } else { NoteKind::ResultFail };
        if !fine {
            self.note(&agent, NoteKind::Risk, &format!("{role} found a bug"));
        }
        self.note(&agent, kind, "the result");
        self.ends(&agent);
    }

    fn note(&mut self, agent: &Agent, kind: NoteKind, title: &str) {
        let note = NewNote { kind, title: title.into(), body: String::new() };
        let reply = self.c.ask(Request::AddNote { origin: Self::by(agent), note });
        assert!(matches!(reply, Reply::Notes(_)), "{reply:?}");
    }

    #[track_caller]
    fn approval(&mut self, stage: &str) -> Flow {
        let id =
            PlanRef { plan: self.plan.clone(), stage: Some(stage.into()).filter(|s: &String| s != "end") };
        let id = id.flow();
        self.until(|s| s.flow(&id).filter(|flow| flow.stage == Stage::Approval).cloned())
    }

    fn approve(flow: &Flow) -> Request {
        let commit = |repo: &RepoChanges| RepoCommit {
            root: repo.root.clone(),
            message: repo.message.clone(),
            leave_out: vec![],
        };
        Request::Approve {
            origin: Origin::default(),
            flow: flow.id.clone(),
            revision: flow.revision,
            commits: flow.repos.iter().map(commit).collect(),
        }
    }

    fn log(&self, repo: &str, branch: &str) -> Vec<String> {
        let log = git(&self.core, repo, &["log", "--topo-order", "--format=%s", branch]);
        log.lines().map(str::to_owned).collect()
    }

    fn show(&self, repo: &str, path: &str) -> String {
        git(&self.core, repo, &["show", path])
    }

    fn branches(&self, repo: &str) -> Vec<String> {
        let all = git(&self.core, repo, &["branch", "-a", "--format=%(refname:short)"]);
        all.lines().map(str::to_owned).collect()
    }

    /// Nothing tells that we were in a repository.
    #[track_caller]
    fn no_traces(&self) {
        for repo in ["api", "web"] {
            assert_eq!(git(&self.core, repo, &["worktree", "list"]).lines().count(), 1);
            let mut all = git(&self.core, repo, &["log", "--all", "--format=%B%an%ae%cn%ce%D"]);
            all += &self.branches(repo).join("\n");
            let all = all.to_lowercase();
            for text in ["better-code", "better code", "claude", "wip/", "worktree", "bcode"] {
                assert!(!all.contains(text), "{text:?} in {all}");
            }
        }
        assert!(!self.core.path(&format!("worktrees/{}", self.plan)).exists());
    }

    fn restart(&mut self) {
        self.core.restart();
        self.c = self.core.connect();
    }
}
