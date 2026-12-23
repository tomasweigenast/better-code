//! `bcode project`, and what other commands need to know about projects.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bc_client::Client;
use bc_proto::{Folder, NewFolder, Origin, Project, Reply, Request, Snapshot};

use crate::args;
use crate::input::origin;
use crate::output::{Cell, Style, confirm, print, print_json, print_table};

pub fn run(command: args::Project) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let find = |wanted: &str| find(&snapshot.projects, wanted);
    let reply = match command {
        args::Project::Ls { json } => return ls(&snapshot.projects, json),
        args::Project::New { name, dirs } => {
            let folders = dirs.iter().map(|dir| Ok(NewFolder { path: directory(dir)?, alias: None }));
            client.request(&Request::CreateProject { name, folders: folders.collect::<Result<_>>()? })?
        }
        args::Project::Rename { project, name } => {
            client.request(&Request::RenameProject { project: find(&project)?.id, name })?;
            return Ok(());
        }
        args::Project::Rm { project, yes } => {
            let project = find(&project)?;
            if !yes {
                ensure!(io::stdin().is_terminal(), "pass --yes to forget project \"{}\"", project.name);
                let question = format!(
                    "Forget project \"{}\" and its sessions? Its directories are not touched.",
                    project.name
                );
                if !confirm(&question, false)? {
                    return Ok(());
                }
            }
            client.request(&Request::DeleteProject { project: project.id })?;
            return Ok(());
        }
        args::Project::Add { project, dir, alias } => {
            let folder = NewFolder { path: directory(&dir)?, alias };
            client.request(&Request::AddFolder { project: find(&project)?.id, folder })?
        }
        args::Project::Remove { project, folder } => {
            let folder = find_folder(find(&project)?, &folder)?.id;
            client.request(&Request::RemoveFolder { folder })?
        }
        args::Project::Primary { project, folder } => {
            let folder = find_folder(find(&project)?, &folder)?.id;
            client.request(&Request::UpdateFolder { folder, alias: None, primary: true })?
        }
    };
    let Reply::Project(project) = reply else { bail!("unexpected reply") };
    ls(&[project], false)
}

fn ls(projects: &[Project], json: bool) -> Result<()> {
    if json {
        return print_json(&projects);
    }
    if projects.is_empty() {
        return print("no projects; create one with `bcode project new <name> <dir>...`\n");
    }
    let mut rows: Vec<[Cell; 5]> = Vec::new();
    for project in projects {
        for (i, folder) in project.folders.iter().enumerate() {
            let (id, name) =
                if i == 0 { (project.id.to_string(), &*project.name) } else { Default::default() };
            let primary = if folder.primary { "primary" } else { "" };
            rows.push([
                id.into(),
                name.into(),
                (&*folder.alias).into(),
                Cell::new(primary, Style::Dim),
                folder.path.to_string_lossy().into(),
            ]);
        }
    }
    print_table(["ID", "PROJECT", "FOLDER", "", "PATH"], rows)
}

pub fn snapshot(client: &mut Client) -> Result<Snapshot> {
    match client.request(&Request::Snapshot)? {
        Reply::Snapshot(snapshot) => Ok(snapshot),
        _ => bail!("unexpected reply"),
    }
}

/// The project that a command is about, found as the core does: the one given,
/// the one of the agent or session that runs it, or the one of the directory.
pub fn current(client: &mut Client, snapshot: &Snapshot, project: Option<String>) -> Result<Project> {
    let Origin { session, agent, directory, project } = origin(project)?;
    if project.is_none() {
        let of_agent = agent.and_then(|id| snapshot.agent(&id)).map(|a| a.project);
        let of_session = || session.and_then(|id| snapshot.session(&id)).map(|s| s.project);
        if let Some(project) = of_agent.or_else(of_session).and_then(|id| snapshot.project(id)) {
            return Ok(project.clone());
        }
    }
    match client.request(&Request::Resolve { directory, project })? {
        Reply::Resolved { project, .. } => Ok(project),
        _ => bail!("unexpected reply"),
    }
}

/// An existing directory as projects keep it: absolute, without links.
pub fn directory(path: &Path) -> Result<PathBuf> {
    let full = path.canonicalize().with_context(|| format!("can't open {}", path.display()))?;
    ensure!(full.is_dir(), "{} is not a directory", path.display());
    ensure!(full.to_str().is_some(), "the name of {} is not UTF-8; rename it", path.display());
    Ok(full)
}

/// By name, or by id if no name is the same.
pub fn find<'a>(projects: &'a [Project], wanted: &str) -> Result<&'a Project> {
    let name = wanted.trim().to_lowercase();
    let by_name = projects.iter().find(|p| p.name.to_lowercase() == name);
    by_name.or_else(|| projects.iter().find(|p| p.id.to_string() == name)).with_context(|| {
        if projects.is_empty() {
            return format!("there is no project \"{wanted}\"");
        }
        let names: Vec<_> = projects.iter().map(|p| format!("\"{}\"", p.name)).collect();
        format!("there is no project \"{wanted}\"; the projects are {}", names.join(", "))
    })
}

/// By alias, or by path (also of a directory that is gone).
fn find_folder<'a>(project: &'a Project, wanted: &str) -> Result<&'a Folder> {
    let by_alias = project.folders.iter().find(|f| f.alias.to_lowercase() == wanted.to_lowercase());
    let path = Path::new(wanted);
    let path = path.canonicalize().unwrap_or_else(|_| path.into());
    by_alias.or_else(|| project.folders.iter().find(|f| f.path == path)).with_context(|| {
        let aliases: Vec<_> = project.folders.iter().map(|f| &*f.alias).collect();
        format!("project \"{}\" has no folder \"{wanted}\"; it has {}", project.name, aliases.join(", "))
    })
}

/// Offers to create a project for a directory that is in none.
pub fn offer(client: &mut Client, directory: &Path) -> Result<()> {
    let folder = directory.ancestors().find(|d| d.join(".git").exists()).unwrap_or(directory);
    let Some(name) = folder.file_name() else { return Ok(()) };
    let name = name.to_string_lossy().into_owned();
    let question = format!(
        "{} is not in any project. Create project \"{name}\" with {}?",
        directory.display(),
        folder.display()
    );
    if confirm(&question, true)? {
        let folders = vec![NewFolder { path: folder.into(), alias: None }];
        client.request(&Request::CreateProject { name, folders })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: i64, name: &str) -> Project {
        let folder = |id, alias: &str| Folder {
            id,
            alias: alias.into(),
            path: format!("/none/{alias}").into(),
            repo: None,
            primary: id == 1,
        };
        Project {
            id,
            name: name.into(),
            folders: vec![folder(1, "Api"), folder(2, "web")],
            config: Default::default(),
            created_at: 0,
        }
    }

    #[test]
    fn finds_projects_by_name_before_id() {
        let projects = [project(1, "2"), project(2, "Shop"), project(3, "x")];
        let id = |wanted| find(&projects, wanted).map(|p| p.id).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((id("2"), id("shop"), id("3")), (1, 2, 3));
        let error = find(&projects, "nope").unwrap_err().to_string();
        assert_eq!(error, "there is no project \"nope\"; the projects are \"2\", \"Shop\", \"x\"");
    }

    #[test]
    fn finds_folders_by_alias_or_path() {
        let project = project(1, "x");
        assert_eq!(find_folder(&project, "api").unwrap().id, 1);
        assert_eq!(find_folder(&project, "/none/web").unwrap().id, 2);
        let error = find_folder(&project, "nope").unwrap_err().to_string();
        assert_eq!(error, "project \"x\" has no folder \"nope\"; it has Api, web");
    }

    #[test]
    fn directories_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(directory(&dir.path().join(".")).unwrap(), dir.path().canonicalize().unwrap());
        assert!(directory(&dir.path().join("nope")).unwrap_err().to_string().contains("can't open"));
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(directory(&file).unwrap_err().to_string().contains("not a directory"));
    }
}
