//! The files of a plan, and the plan that they make.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bc_client::{Client, Refused, call};
use bc_proto::{PlanSource, Reply, Request};

use super::check;
use crate::input::{self, origin, piped};
use crate::output::{print, print_text};
use crate::projects::{current, snapshot};

const PLAN: &str = "plan.yml";

pub fn new(name: String, file: Option<PathBuf>, project: Option<String>) -> Result<()> {
    let text = match file {
        Some(file) => Some(input::file(&file)?).filter(|text| !text.trim().is_empty()),
        None => piped()?,
    };
    let text = text.context("the plan is empty; pass its plan.yml in the standard input or with --file")?;
    save(&name, PLAN, text, project.clone())?;
    print(&format!("saved the plan.yml of {name}\n"))?;
    check(PlanSource::Saved(name), project).map_err(|e| match e.downcast_ref::<Refused>() {
        Some(_) => e.context("it is saved, but something is wrong; correct it and save it again"),
        None => e,
    })
}

pub fn put(name: String, file: String, project: Option<String>) -> Result<()> {
    ensure!(
        !file.is_empty() && !file.starts_with('.') && !file.contains(['/', '\\']),
        "\"{file}\" can't be the name of a file of a plan: it has no directories and does not start with a dot"
    );
    let text = piped()?.context("the file is empty; pass its text in the standard input")?;
    save(&name, &file, text, project)?;
    print(&format!("saved {file}\n"))
}

fn save(plan: &str, file: &str, text: String, project: Option<String>) -> Result<()> {
    let (plan, file) = (plan.into(), file.into());
    call(&Request::PutPlanFile { origin: origin(project)?, plan, file, text })?;
    Ok(())
}

pub fn list(plan: String, project: Option<String>) -> Result<()> {
    let Reply::Names(names) = call(&Request::PlanFiles { origin: origin(project)?, plan })? else {
        bail!("unexpected reply")
    };
    if names.is_empty() { print("no files\n") } else { print_text(&names.join("\n")) }
}

pub fn show(plan: String, file: Option<String>, project: Option<String>) -> Result<()> {
    let file = file.unwrap_or_else(|| PLAN.into());
    let text = text(&Request::PlanFile { origin: origin(project)?, plan, file })?;
    // Exact for a program, which may save it again.
    if io::stdout().is_terminal() { print_text(&text) } else { print(&text) }
}

pub fn path(plan: String, project: Option<String>) -> Result<()> {
    print_text(&text(&Request::PlanDir { origin: origin(project)?, plan })?)
}

fn text(request: &Request) -> Result<String> {
    match call(request)? {
        Reply::Text(text) => Ok(text),
        _ => bail!("unexpected reply"),
    }
}

pub fn validate(wanted: &str, project: Option<String>) -> Result<()> {
    check(source(wanted)?, project)
}

fn check(source: PlanSource, project: Option<String>) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let request = Request::CheckPlan { origin: origin(project.clone())?, source };
    let Reply::PlanCheck(check) = client.request(&request)? else { bail!("unexpected reply") };
    let snapshot = snapshot(&mut client)?;
    check::show(&check, &current(&mut client, &snapshot, project)?)
}

pub fn submit(wanted: &str, start: bool, project: Option<String>) -> Result<()> {
    let request = Request::SubmitPlan { origin: origin(project)?, source: source(wanted)?, start };
    let Reply::Plan(plan) = call(&request)? else { bail!("unexpected reply") };
    let id = &plan.id;
    print(&if start {
        format!("started {id}; follow it with `bcode plan status {id}`\n")
    } else {
        format!("submitted {id}; the user starts it in the app or with `bcode plan start {id}`\n")
    })
}

/// A saved plan by its name, or the text of a file and of the ones that it
/// mentions.
fn source(wanted: &str) -> Result<PlanSource> {
    let path = Path::new(wanted);
    let named = !wanted.contains('/') && !path.extension().is_some_and(|e| e == "yml" || e == "yaml");
    if named && !path.is_file() {
        return Ok(PlanSource::Saved(wanted.into()));
    }
    let plan = input::file(path)?;
    let mentioned = bc_domain::plan::mentioned(&plan).with_context(|| wanted.to_owned())?;
    let directory = path.parent().unwrap_or(Path::new(""));
    let read = |file: String| {
        let text = input::file(&directory.join(&file)).context("a stage has a prompt that is missing")?;
        Ok((file, text))
    };
    let files = mentioned.into_iter().map(read).collect::<Result<_>>()?;
    Ok(PlanSource::Text { plan, files })
}
