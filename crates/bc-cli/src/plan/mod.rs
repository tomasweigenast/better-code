//! `bcode plan`: work split in stages, from its `plan.yml` to the end of all of
//! them.

mod check;
mod logs;
mod report;
mod source;

use anyhow::{Context, Result, bail, ensure};
use bc_client::Client;
use bc_domain::plan::{parse_sheet, sheet};
use bc_proto::{
    Cleaned, Executor, Plan, PlanRef, PlanStage, ProjectId, Question, Reply, Request, Snapshot, Stage,
    StageSwitch,
};

use crate::args::{self, ExecutorKind, PlanCommand};
use crate::input::{origin, stdin};
use crate::output::{Cell, print, print_json, print_table, print_text};
use crate::projects::{current, snapshot};
use crate::queue::first_line;
use crate::{agents, ask, workflow};

/// What commands call the end of a plan, when its stages are put together.
const END: &str = "end";

pub fn run(args::Plan { command, project }: args::Plan) -> Result<()> {
    match command {
        PlanCommand::New { name, file } => source::new(name, file, project),
        PlanCommand::Put { name, file } => source::put(name, file, project),
        PlanCommand::Show { name, list: true, .. } => source::list(name, project),
        PlanCommand::Show { name, file, .. } => source::show(name, file, project),
        PlanCommand::Path { name } => source::path(name, project),
        PlanCommand::Criteria { plan, set } => {
            let Chosen { mut client, plan, .. } = choose(&plan, project)?;
            if !set {
                return print_text(&sheet(&plan.spec));
            }
            let stages = parse_sheet(&stdin()?)?;
            let request = Request::SetCriteria { origin: origin(None)?, plan: plan.id.clone(), stages };
            let Reply::Plan(_) = client.request(&request)? else { bail!("unexpected reply") };
            print(&format!(
                "the criteria of {} are saved; see them with `bcode plan validate {}`\n",
                plan.id, plan.id
            ))
        }
        PlanCommand::Validate { plan } => source::validate(&plan, project),
        PlanCommand::Submit { plan, start } => source::submit(&plan, start, project),
        PlanCommand::Ls { json } => ls(json, project),
        PlanCommand::Status { plan, json } => {
            let Chosen { snapshot, plan, .. } = choose(&plan, project)?;
            if json { print_json(&plan) } else { print_text(&report::whole(&snapshot, &plan)) }
        }
        PlanCommand::Logs { plan, stage, follow } => {
            let Chosen { client, plan, .. } = choose(&plan, project)?;
            logs::logs(client, &work(&plan, &stage)?, follow)
        }
        PlanCommand::Approve { plan, stage, options } => {
            let session = Some(choose(&plan, project)?.waiting(&stage)?);
            workflow::approve(args::Approve { session, options }, None)
        }
        PlanCommand::Reject { plan, stage, feedback } => {
            let flow = choose(&plan, project)?.waiting(&stage)?;
            workflow::send_back(Some(flow), feedback.join(" "), None)
        }
        PlanCommand::Answer { plan, stage, text } => answer(&choose(&plan, project)?, &stage, &text),
        PlanCommand::Start { plan } => {
            let Chosen { mut client, plan: Plan { id, .. }, .. } = choose(&plan, project)?;
            client.request(&Request::StartPlan { origin: origin(None)?, plan: id.clone() })?;
            print(&format!("started {id}; follow it with `bcode plan status {id}`\n"))
        }
        PlanCommand::Retry { plan, stage } => {
            let Chosen { mut client, plan, .. } = choose(&plan, project)?;
            let name = name(&plan, stage.as_deref())?;
            client.request(&Request::RetryPlan { origin: origin(None)?, plan: plan.id, stage })?;
            print(&format!("trying {name} again\n"))
        }
        PlanCommand::Cancel { plan, stage } => {
            let Chosen { mut client, plan, .. } = choose(&plan, project)?;
            let name = name(&plan, stage.as_deref())?;
            let id = plan.id;
            let again = match &stage {
                Some(stage) => format!("bcode plan retry {id} {stage}"),
                None => format!("bcode plan start {id}"),
            };
            client.request(&Request::CancelPlan { origin: origin(None)?, plan: id, stage })?;
            print(&format!("stopped {name}; its files stay as they are. Go on with `{again}`\n"))
        }
        PlanCommand::Switch { plan, stage, choice, executor } => {
            let Chosen { mut client, plan, .. } = choose(&plan, project)?;
            let name = name(&plan, Some(&stage))?;
            let executor = executor.map(|executor| match executor {
                ExecutorKind::Session => Executor::Session,
                ExecutorKind::Headless => Executor::Headless,
            });
            let to = StageSwitch { executor, agent: agents::choice(choice) };
            client.request(&Request::SwitchStage { origin: origin(None)?, plan: plan.id, stage, to })?;
            print(&format!("changed who does {name}\n"))
        }
        PlanCommand::Clean { plan, force } => {
            let Chosen { mut client, plan: Plan { id, .. }, .. } = choose(&plan, project)?;
            let request = Request::CleanPlan { origin: origin(None)?, plan: id.clone(), force };
            let Reply::Cleaned(cleaned) = client.request(&request)? else { bail!("unexpected reply") };
            let mut out = format!("cleaned {id}\n{}", report::cleaned(&cleaned));
            if !cleaned.kept.is_empty() && !force {
                out.push_str(&format!("`bcode plan clean {id} --force` removes it too.\n"));
            }
            print_text(&out)
        }
        PlanCommand::Rm { plan, force } => {
            let Chosen { mut client, plan: Plan { id, .. }, .. } = choose(&plan, project)?;
            let request = Request::RemovePlan { origin: origin(None)?, plan: id.clone(), force };
            let cleaned = match client.request(&request)? {
                Reply::Cleaned(cleaned) => cleaned,
                Reply::Ok => Cleaned::default(),
                _ => bail!("unexpected reply"),
            };
            print_text(&format!("forgot {id}\n{}", report::cleaned(&cleaned)))
        }
    }
}

fn ls(json: bool, project: Option<String>) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let project = current(&mut client, &snapshot, project)?;
    let plans: Vec<_> = snapshot.plans.iter().filter(|plan| plan.project == project.id).collect();
    if json {
        return print_json(&plans);
    }
    if plans.is_empty() {
        return print("no plans\n");
    }
    let rows: Vec<[Cell; 6]> = plans.iter().map(|plan| report::row(&snapshot, plan)).collect();
    print_table(["PLAN", "STATUS", "STAGES", "WAITS FOR", "AGE", "TITLE"], rows)
}

fn answer(chosen: &Chosen, stage: &str, text: &[String]) -> Result<()> {
    let work = work(&chosen.plan, stage)?;
    let questions: Vec<_> = questions(&chosen.snapshot, &work).collect();
    match questions[..] {
        [] => bail!("no question of {} waits for an answer; see `bcode questions`", work_name(&work)),
        [question] => ask::answer(question.id, text),
        _ => {
            let list: Vec<_> =
                questions.iter().map(|q| format!("\n  q{} {}", q.id, first_line(&q.text))).collect();
            bail!("which question? Answer it with `bcode answer <question> <answer>`:{}", list.concat())
        }
    }
}

/// The questions that somebody who does this work asked.
fn questions<'a>(snapshot: &'a Snapshot, work: &'a PlanRef) -> impl Iterator<Item = &'a Question> {
    snapshot.questions.iter().filter(move |question| {
        let agent = question.agent.as_ref().and_then(|id| snapshot.agent(id));
        let session = question.session.as_ref().and_then(|id| snapshot.session(id));
        // An agent that a stage asked for help knows only its session.
        let plan = agent.and_then(|a| a.plan.as_ref()).or_else(|| session.and_then(|s| s.plan.as_ref()));
        plan == Some(work)
    })
}

/// The plan that a command is about.
struct Chosen {
    client: Client,
    snapshot: Snapshot,
    plan: Plan,
}

impl Chosen {
    /// The flow of a stage, or of the end, that waits for approval.
    fn waiting(&self, stage: &str) -> Result<String> {
        let work = work(&self.plan, stage)?;
        let flow = work.flow();
        if self.snapshot.flow(&flow).is_some_and(|flow| flow.stage == Stage::Approval) {
            return Ok(flow);
        }
        let stage = work.stage.as_deref().and_then(|stage| self.plan.stage(stage));
        let state = stage.map(|stage| report::state(&self.snapshot, &self.plan, stage).text);
        bail!(
            "{} does not wait for approval{}",
            work_name(&work),
            state.map(|state| format!(": {state}")).unwrap_or_default()
        )
    }
}

fn choose(wanted: &str, project: Option<String>) -> Result<Chosen> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let project = match project {
        Some(_) => Some(current(&mut client, &snapshot, project)?.id),
        None => None,
    };
    let plan = find(&snapshot.plans, wanted, project)?.clone();
    Ok(Chosen { client, snapshot, plan })
}

/// By id or the start of an id.
fn find<'a>(plans: &'a [Plan], wanted: &str, project: Option<ProjectId>) -> Result<&'a Plan> {
    ensure!(!wanted.is_empty(), "which plan? See `bcode plan ls`");
    let plans = || plans.iter().filter(|plan| project.is_none_or(|id| plan.project == id));
    if let Some(plan) = plans().find(|plan| plan.id == wanted) {
        return Ok(plan);
    }
    let found: Vec<_> = plans().filter(|plan| plan.id.starts_with(wanted)).collect();
    match found[..] {
        [] => bail!(
            "there is no plan \"{wanted}\"; see `bcode plan ls`, or hand it over with `bcode plan submit`"
        ),
        [plan] => Ok(plan),
        _ => {
            let ids: Vec<_> = found.iter().map(|plan| &*plan.id).collect();
            bail!("\"{wanted}\" can be any of the plans {}; use the id", ids.join(", "))
        }
    }
}

fn find_stage<'a>(plan: &'a Plan, wanted: &str) -> Result<&'a PlanStage> {
    plan.stage(wanted).with_context(|| {
        let ids: Vec<_> = plan.stages.iter().map(|stage| &*stage.id).collect();
        format!("{} has no stage \"{wanted}\"; its stages are {}", plan.id, ids.join(", "))
    })
}

/// A stage, or the end of the plan.
fn work(plan: &Plan, wanted: &str) -> Result<PlanRef> {
    if wanted == END && plan.stage(wanted).is_none() {
        return Ok(PlanRef { plan: plan.id.clone(), stage: None });
    }
    find_stage(plan, wanted).map(|stage| PlanRef::stage(&plan.id, &stage.id))
}

fn work_name(work: &PlanRef) -> String {
    if work.stage.is_some() { work.flow() } else { format!("the end of {}", work.plan) }
}

/// What to call the plan, or one of its stages, which has to exist.
fn name(plan: &Plan, stage: Option<&str>) -> Result<String> {
    match stage {
        Some(stage) => Ok(PlanRef::stage(&plan.id, &find_stage(plan, stage)?.id).flow()),
        None => Ok(plan.id.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::report::tests::plan;
    use super::*;

    #[test]
    fn finds_plans_by_the_start_of_the_id() {
        let plans = ["m9", "m9-2", "login"].map(|id| plan(id, &[]));
        let id = |wanted| find(&plans, wanted, None).map(|p| &*p.id).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((id("m9"), id("m9-"), id("l")), ("m9", "m9-2", "login"));
        let error = |wanted, project| find(&plans, wanted, project).unwrap_err().to_string();
        assert_eq!(error("m", None), "\"m\" can be any of the plans m9, m9-2; use the id");
        assert!(error("x", None).starts_with("there is no plan \"x\""));
        assert!(error("m9", Some(2)).starts_with("there is no plan \"m9\""), "of another project");
        assert!(error("", None).contains("which plan"));
    }

    #[test]
    fn the_end_is_not_a_stage_unless_there_is_one() {
        let of = |stages: &[&str], wanted| work(&plan("m9", stages), wanted).map(|work| work.stage);
        assert_eq!(of(&["api"], "end").unwrap(), None);
        assert_eq!(of(&["api", "end"], "end").unwrap(), Some("end".into()));
        let error = of(&["api", "web"], "x").unwrap_err().to_string();
        assert_eq!(error, "m9 has no stage \"x\"; its stages are api, web");
    }
}
