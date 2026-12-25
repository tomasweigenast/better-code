//! How a plan is told.

use bc_domain::plan::{evidence, label, listed};
use bc_proto::{
    Activity, AgentStatus, CheckState, Cleaned, FinishKind, FinishStep, Flow, Kept, Plan, PlanRef, PlanRepo,
    PlanStage, PlanStatus, Proof, Snapshot, Stage, StageStatus, StepState, now,
};

use super::{END, questions};
use crate::output::{Cell, Style, age};
use crate::queue::first_line;
use crate::workflow::report::{after_stop, field, short, stage as flow_stage};

/// What a stage is doing.
pub struct State {
    pub text: String,
    /// What the user has to give it.
    waits: Option<&'static str>,
}

impl State {
    fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), waits: None }
    }

    fn waiting(text: impl Into<String>, waits: &'static str) -> Self {
        Self { text: text.into(), waits: Some(waits) }
    }
}

pub fn state(snapshot: &Snapshot, plan: &Plan, stage: &PlanStage) -> State {
    let work = PlanRef::stage(&plan.id, &stage.id);
    match stage.status {
        StageStatus::Pending => {
            let undone = |id: &&String| plan.stage(id).is_some_and(|s| s.status != StageStatus::Done);
            let depends = plan.spec.stage(&stage.id).map(|spec| &*spec.depends_on).unwrap_or_default();
            let after: Vec<_> = depends.iter().filter(undone).map(|id| &**id).collect();
            if after.is_empty() {
                State::new("pending")
            } else {
                State::new(format!("pending, after {}", after.join(", ")))
            }
        }
        StageStatus::Preparing => {
            stuck(snapshot, &work).unwrap_or_else(|| State::new("preparing its worktrees"))
        }
        StageStatus::Running => stuck(snapshot, &work).unwrap_or_else(|| running(snapshot, &work)),
        StageStatus::Interrupted => State::waiting("interrupted", "a retry"),
        StageStatus::Done => State::new("done"),
        StageStatus::Failed => State::waiting("failed", "a retry"),
        StageStatus::Blocked => State::new("blocked by one that failed"),
        StageStatus::Cancelled => State::waiting("cancelled", "a retry"),
    }
}

/// Whether somebody who does this work can't go on without the user.
fn stuck(snapshot: &Snapshot, work: &PlanRef) -> Option<State> {
    if questions(snapshot, work).next().is_some() {
        return Some(State::waiting("waits for an answer", "an answer"));
    }
    let sessions = || snapshot.sessions.iter().filter(|s| s.running() && s.plan.as_ref() == Some(work));
    if sessions().any(|s| s.live.state == Activity::Permission) {
        return Some(State::waiting("waits for a permission", "a permission"));
    }
    // Not while its work is checked, when it has nothing to do.
    let its_turn = snapshot
        .flow(&work.flow())
        .is_none_or(|flow| matches!(flow.stage, Stage::Working | Stage::Fixing | Stage::Continuing));
    if its_turn && sessions().any(|s| s.live.state == Activity::Waiting) {
        return Some(State::waiting("waits for you in its session", "you in a session"));
    }
    let mut agents = snapshot.agents.iter().filter(|a| a.plan.as_ref() == Some(work));
    let stalled = agents.find(|a| matches!(a.status, AgentStatus::Stalled { .. }))?;
    Some(State::waiting(format!("its agent {} is stalled", stalled.id), "another agent"))
}

fn running(snapshot: &Snapshot, work: &PlanRef) -> State {
    let Some(flow) = snapshot.flow(&work.flow()) else { return State::new("running") };
    match flow.stage {
        Stage::Approval => State::waiting("waits for your approval", "your approval"),
        Stage::Stopped => State::waiting(flow_stage(flow.stage), "a decision"),
        Stage::Checking => {
            let running = flow.checks.iter().filter(|check| check.state == CheckState::Running);
            let names: Vec<_> = running.map(|check| &*check.name).collect();
            if names.is_empty() {
                State::new("checking")
            } else {
                State::new(format!("checking ({})", names.join(", ")))
            }
        }
        stage => State::new(flow_stage(stage)),
    }
}

/// Everything that the user has to do for the plan to go on.
fn waits(snapshot: &Snapshot, plan: &Plan) -> Vec<String> {
    match plan.status {
        PlanStatus::Draft => return vec!["its start".into()],
        PlanStatus::Stopped => return vec!["you to go on".into()],
        PlanStatus::Done => return vec![],
        PlanStatus::Running | PlanStatus::Closing => {}
    }
    let of_stage =
        |stage: &PlanStage| state(snapshot, plan, stage).waits.map(|waits| format!("{waits} ({})", stage.id));
    let mut out: Vec<_> = plan.stages.iter().filter_map(of_stage).collect();
    let end = PlanRef { plan: plan.id.clone(), stage: None };
    let state = stuck(snapshot, &end).or_else(|| snapshot.flow(&end.flow()).map(|_| running(snapshot, &end)));
    out.extend(state.and_then(|state| state.waits).map(|waits| format!("{waits} ({END})")));
    out.extend(plan.failed_step().map(|step| format!("a retry ({})", finish_name(step.kind))));
    out
}

fn status(plan: &Plan) -> &'static str {
    match plan.status {
        PlanStatus::Draft => "not started",
        PlanStatus::Running => "running",
        PlanStatus::Stopped => "stopped",
        PlanStatus::Closing => "putting it together",
        PlanStatus::Done => "done",
    }
}

fn progress(plan: &Plan) -> String {
    let done = plan.stages.iter().filter(|stage| stage.status == StageStatus::Done).count();
    format!("{done}/{}", plan.stages.len())
}

pub fn row(snapshot: &Snapshot, plan: &Plan) -> [Cell; 6] {
    let waits = waits(snapshot, plan).join(", ");
    let style = match plan.status {
        _ if plan.active() => Style::Active,
        PlanStatus::Done => Style::Dim,
        _ => Style::Plain,
    };
    [
        (&*plan.id).into(),
        Cell::new(status(plan), style),
        progress(plan).into(),
        Cell::new(waits, Style::Attention),
        age(now() - plan.created_at).into(),
        (&*plan.spec.title).into(),
    ]
}

/// All that is known of it.
pub fn whole(snapshot: &Snapshot, plan: &Plan) -> String {
    let id = &plan.id;
    let time = plan.started_at.map(|start| format!(", {}", age(plan.ended_at.unwrap_or_else(now) - start)));
    let mut out = format!(
        "{}: {}, {} stages done{}\n",
        titled(id, &plan.spec.title),
        status(plan),
        progress(plan),
        time.unwrap_or_default()
    );
    if !plan.spec.description.is_empty() {
        field(&mut out, "About", &plan.spec.description);
    }
    let waits = waits(snapshot, plan);
    if !waits.is_empty() {
        field(&mut out, "Waits for", &waits.join(", "));
    }
    if matches!(plan.status, PlanStatus::Draft | PlanStatus::Stopped) {
        field(&mut out, "Next", &format!("`bcode plan start {id}`"));
    }
    for one in &plan.stages {
        out.push('\n');
        stage(&mut out, snapshot, plan, one);
    }
    criteria_summary(&mut out, plan);
    let ending = matches!(plan.status, PlanStatus::Closing | PlanStatus::Done)
        || plan.finish.iter().any(|step| step.state != StepState::Pending)
        || plan.repos.iter().any(|repo| repo.problem.is_some());
    if ending {
        end(&mut out, snapshot, plan);
    }
    out
}

fn titled(id: &str, title: &str) -> String {
    if title.is_empty() { id.into() } else { format!("{id} ({title})") }
}

fn stage(out: &mut String, snapshot: &Snapshot, plan: &Plan, stage: &PlanStage) {
    let work = PlanRef::stage(&plan.id, &stage.id);
    let title = plan.spec.stage(&stage.id).map_or("", |spec| &spec.title);
    let flow = snapshot.flow(&work.flow());
    out.push_str(&format!("{}: {}", titled(&stage.id, title), state(snapshot, plan, stage).text));
    if let Some(flow) = flow {
        out.push_str(&format!(", round {}/{}", flow.round, flow.max_rounds));
    }
    if let Some(start) = stage.started_at {
        out.push_str(&format!(", {}", age(stage.ended_at.unwrap_or_else(now) - start)));
    }
    out.push('\n');
    if !stage.repos.is_empty() {
        field(out, "  Branch", &stage.branch);
    }
    for repo in &stage.repos {
        if repo.commits.is_empty() && repo.declared {
            out.push_str(&format!("  {}: no commits\n", repo.name));
        }
        for commit in &repo.commits {
            out.push_str(&format!("  {}: {} {}\n", repo.name, short(&commit.id), commit.title));
        }
    }
    if stage.status.active() {
        if let Some(session) = &stage.session {
            field(out, "  Session", &format!("{session}, see it with `bcode attach {session}`"));
        } else if let Some(agent) = &stage.agent {
            field(
                out,
                "  Agent",
                &format!("{agent}, see it with `bcode plan logs {} {}`", plan.id, stage.id),
            );
        }
    }
    // What stopped a stage that failed is also its error, which is told below.
    let told = |reason: &&String| stage.error.as_ref() != Some(*reason);
    if let Some(reason) = flow.and_then(|flow| flow.reason.as_ref()).filter(told) {
        field(out, "  Why", reason);
    }
    flow.into_iter().for_each(|flow| dismissed(out, flow));
    stage.warnings.iter().for_each(|warning| field(out, "  Warning", warning));
    criteria(out, plan, stage);
    if let Some(error) = &stage.error {
        field(out, "  Error", error);
    }
    asked(out, snapshot, &work);
    let (plan, id) = (&plan.id, &stage.id);
    match (stage.status, flow) {
        (StageStatus::Running, Some(flow)) => decide(out, flow, plan, id),
        (StageStatus::Failed | StageStatus::Interrupted | StageStatus::Cancelled, _) => {
            field(out, "  Next", &format!("`bcode plan retry {plan} {id}`"));
        }
        _ => {}
    }
}

/// Each criterion of a stage with what checked it. The unverified come first.
fn criteria(out: &mut String, plan: &Plan, stage: &PlanStage) {
    let Some(spec) = plan.spec.stage(&stage.id) else { return };
    if spec.criteria.is_empty() {
        return;
    }
    out.push_str("  Criteria:\n");
    for (number, text, proof) in listed(spec, Some(stage)) {
        let why = evidence(&proof);
        let why = if why.is_empty() { String::new() } else { format!(": {why}") };
        out.push_str(&format!("    {number}. [{}] {text}{why}\n", label(&proof)));
    }
}

/// The end of the plan: the criteria that nothing checked come first, then
/// how many were checked by what.
fn criteria_summary(out: &mut String, plan: &Plan) {
    let all: Vec<(&str, usize, String, Proof)> = plan
        .spec
        .stages
        .iter()
        .flat_map(|spec| {
            let state = plan.stage(&spec.id);
            listed(spec, state).into_iter().map(move |(number, text, proof)| (&*spec.id, number, text, proof))
        })
        .collect();
    if all.is_empty() {
        return;
    }
    let count = |want: fn(&Proof) -> bool| all.iter().filter(|(_, _, _, proof)| want(proof)).count();
    let tested = count(|p| matches!(p, Proof::Tested { .. }));
    let reviewed = count(|p| matches!(p, Proof::Reviewed { .. }));
    let unmet = count(|p| matches!(p, Proof::Unmet { .. }));
    let unverified = count(|p| matches!(p, Proof::Unverified));
    out.push('\n');
    for (stage, number, text, _) in all.iter().filter(|(_, _, _, proof)| matches!(proof, Proof::Unverified)) {
        out.push_str(&format!("Not checked: {stage} {number}. {text}\n"));
    }
    out.push_str(&format!(
        "Criteria: {tested} tested, {reviewed} reviewed, {unmet} not met, {unverified} not checked\n"
    ));
}

/// The risks that whoever did the work says are not real, and why.
fn dismissed(out: &mut String, flow: &Flow) {
    for risk in &flow.dismissed {
        field(out, "  Dismissed by the agent", &format!("{}\n{}", risk.title, risk.reason));
    }
}

/// What the user can do about work whose checks are over.
fn decide(out: &mut String, flow: &Flow, plan: &str, stage: &str) {
    match flow.stage {
        Stage::Approval => {
            let next = format!(
                "`bcode workflow status {}`, `bcode plan approve {plan} {stage}` or `bcode plan reject {plan} {stage} <feedback>`",
                flow.id
            );
            field(out, "  Next", &next);
        }
        Stage::Stopped => field(out, "  Next", &after_stop(flow)),
        _ => {}
    }
}

/// The questions that keep some work from going on.
fn asked(out: &mut String, snapshot: &Snapshot, work: &PlanRef) {
    for question in questions(snapshot, work) {
        let (id, stage) = (question.id, work.stage.as_deref().unwrap_or(END));
        field(out, &format!("  Question q{id}"), &first_line(&question.text));
        field(
            out,
            "  Next",
            &format!("`bcode plan answer {} {stage} <answer>`; see `bcode questions`", work.plan),
        );
    }
}

fn end(out: &mut String, snapshot: &Snapshot, plan: &Plan) {
    out.push_str("\nAt the end:\n");
    plan.finish.iter().for_each(|one| step(out, one));
    let work = PlanRef { plan: plan.id.clone(), stage: None };
    asked(out, snapshot, &work);
    if let Some(flow) = snapshot.flow(&work.flow()) {
        if let Some(reason) = &flow.reason {
            field(out, "  Why", reason);
        }
        dismissed(out, flow);
        decide(out, flow, &plan.id, END);
    }
    if plan.failed_step().is_some() {
        field(out, "  Next", &format!("correct what is wrong, and `bcode plan retry {}`", plan.id));
    }
    plan.repos.iter().for_each(|one| repo(out, one));
}

fn step(out: &mut String, step: &FinishStep) {
    let state = match step.state {
        StepState::Pending => "pending",
        StepState::Running => "running",
        StepState::Done => "done",
        StepState::Failed => "failed",
    };
    let title = format!("  {state:<7}  {}", finish_name(step.kind));
    match &step.detail {
        Some(detail) => field(out, &title, detail),
        None => out.push_str(&format!("{title}\n")),
    }
}

fn repo(out: &mut String, repo: &PlanRepo) {
    let target = repo.target.as_ref().map(|target| format!(" on {target}")).unwrap_or_default();
    let integrated = if repo.integrated { "integrated" } else { "not integrated" };
    let pushed = if repo.pushed { ", pushed" } else { "" };
    out.push_str(&format!("\n{}{target}: {integrated}{pushed}\n", repo.name));
    if let Some(pr) = &repo.pr {
        field(out, "  PR", pr);
    }
    if let Some(problem) = &repo.problem {
        field(out, "  Problem", problem);
    }
    for commit in &repo.commits {
        out.push_str(&format!("  {} {}\n", short(&commit.id), commit.title));
    }
}

pub fn finish_name(kind: FinishKind) -> &'static str {
    match kind {
        FinishKind::Commit => "commit",
        FinishKind::Merge => "merge",
        FinishKind::Tests => "tests",
        FinishKind::Integrate => "integrate",
        FinishKind::Push => "push",
        FinishKind::Pr => "pr",
        FinishKind::Clean => "clean",
    }
}

/// What is still there, and how to get back what is not.
pub fn cleaned(Cleaned { kept, lost }: &Cleaned) -> String {
    let mut out = String::new();
    if !kept.is_empty() {
        out.push_str("Kept, because it is nowhere else:\n");
        kept.iter().for_each(|one| out.push_str(&format!("  {}\n", kept_line(one))));
    }
    if !lost.is_empty() {
        out.push_str("Removed, although it was nowhere else:\n");
        lost.iter().for_each(|one| out.push_str(&format!("  {}\n", lost_line(one))));
    }
    out
}

fn kept_line(Kept { repo, branch, commit, worktree }: &Kept) -> String {
    let at = commit.as_ref().map(|commit| format!(" at {}", short(commit))).unwrap_or_default();
    match worktree {
        Some(path) => format!("{repo}: {branch}{at}, with uncommitted changes in {}", path.display()),
        None => format!("{repo}: {branch}{at}, with commits that no other branch has"),
    }
}

fn lost_line(Kept { repo, branch, commit, worktree }: &Kept) -> String {
    let changes = if worktree.is_some() { ", and its uncommitted changes" } else { "" };
    match commit {
        // Whole: it is the only way back.
        Some(commit) => format!("{repo}: {branch}{changes}; get it back with `git branch {branch} {commit}`"),
        None => format!("{repo}: {branch}{changes}"),
    }
}

#[cfg(test)]
pub mod tests {
    use bc_proto::{PlanSpec, StageSpec};

    use super::*;

    pub fn plan(id: &str, stages: &[&str]) -> Plan {
        let spec = |id: &&str| StageSpec { id: (*id).into(), ..Default::default() };
        Plan {
            id: id.into(),
            project: 1,
            spec: PlanSpec {
                name: id.into(),
                title: String::new(),
                description: String::new(),
                base: None,
                max_parallel: 3,
                defaults: Default::default(),
                check_agents: Default::default(),
                conflict_agent: Default::default(),
                stages: stages.iter().map(spec).collect(),
                merge: Default::default(),
                finish: vec![],
            },
            status: PlanStatus::Running,
            stages: stages.iter().map(|id| PlanStage { id: (*id).into(), ..Default::default() }).collect(),
            repos: vec![],
            finish: vec![],
            created_at: 0,
            started_at: None,
            ended_at: None,
        }
    }

    #[test]
    fn the_end_says_that_it_waits_for_approval() {
        let mut plan = plan("m9", &["api"]);
        plan.status = PlanStatus::Closing;
        let work = PlanRef { plan: "m9".into(), stage: None };
        let mut flow = crate::workflow::report::tests::flow(vec![]);
        (flow.id, flow.plan, flow.reason) = (work.flow(), Some(work), Some("Not all is well.".into()));
        let (id, title, reason) = ("R1a2b3c".into(), "a.rs:3 it leaks".into(), "b.rs:9 frees it".into());
        flow.dismissed = vec![bc_proto::Dismissed { id, title, reason }];
        let snapshot = Snapshot { flows: vec![flow], ..Snapshot::default() };
        assert_eq!(waits(&snapshot, &plan), ["your approval (end)"]);
        let mut out = String::new();
        end(&mut out, &snapshot, &plan);
        assert!(out.contains("Why: Not all is well."), "{out}");
        assert!(out.contains("Dismissed by the agent: a.rs:3 it leaks\n"), "{out}");
        assert!(out.contains(" b.rs:9 frees it\n"), "{out}");
        assert!(
            out.contains("`bcode plan approve m9 end` or `bcode plan reject m9 end <feedback>`"),
            "{out}"
        );
    }

    #[test]
    fn a_stage_waits_for_the_ones_that_are_not_done() {
        let mut plan = plan("m9", &["api", "web", "app"]);
        plan.spec.stages[2].depends_on = vec!["api".into(), "web".into()];
        let text = |plan: &Plan| state(&Snapshot::default(), plan, &plan.stages[2]).text;
        assert_eq!(text(&plan), "pending, after api, web");
        plan.stages[0].status = StageStatus::Done;
        assert_eq!(text(&plan), "pending, after web");
        plan.stages[1].status = StageStatus::Done;
        assert_eq!(text(&plan), "pending");
    }

    #[test]
    fn says_what_was_kept_and_how_to_get_back_what_was_lost() {
        let kept = |worktree: Option<&str>| Kept {
            repo: "api".into(),
            branch: "wip/m9-api".into(),
            commit: Some("1a2b3c4d5e6f".into()),
            worktree: worktree.map(Into::into),
        };
        let text =
            cleaned(&Cleaned { kept: vec![kept(None), kept(Some("/none/w"))], lost: vec![kept(None)] });
        let expected = "\
Kept, because it is nowhere else:
  api: wip/m9-api at 1a2b3c4, with commits that no other branch has
  api: wip/m9-api at 1a2b3c4, with uncommitted changes in /none/w
Removed, although it was nowhere else:
  api: wip/m9-api; get it back with `git branch wip/m9-api 1a2b3c4d5e6f`
";
        assert_eq!(text, expected);
        assert_eq!(cleaned(&Cleaned::default()), "");
    }
}
