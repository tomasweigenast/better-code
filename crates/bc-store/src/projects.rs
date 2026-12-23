//! Projects and their folders.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use bc_proto::{Folder, FolderId, Project, ProjectId, now};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{Store, path_text};

/// A folder to add to a project. Paths are absolute and canonical.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderSpec {
    pub path: PathBuf,
    /// Defaults to the directory's name, made valid and unique.
    pub alias: Option<String>,
    /// Root of the git repository it is in, if any.
    pub repo: Option<PathBuf>,
}

impl Store {
    pub fn projects(&self) -> Result<Vec<Project>> {
        load_all(&self.conn.lock())
    }

    pub fn project(&self, id: ProjectId) -> Result<Project> {
        load(&self.conn.lock(), id)
    }

    /// The project that has the folder.
    pub fn folder_project(&self, id: FolderId) -> Result<Project> {
        load_by_folder(&self.conn.lock(), id)
    }

    /// The first folder is the primary one.
    pub fn create_project(&self, name: &str, folders: &[FolderSpec]) -> Result<Project> {
        if folders.is_empty() {
            bail!("a project needs at least one folder");
        }
        self.write(|db| {
            let name = free_name(db, name, None)?;
            db.execute(
                "INSERT INTO projects (name, name_key, created_at) VALUES (?1, ?2, ?3)",
                params![name, key(name), now()],
            )?;
            let id = db.last_insert_rowid();
            insert_folders(db, id, &[], folders)?;
            make_first_primary(db, id)?;
            load(db, id)
        })
    }

    pub fn rename_project(&self, id: ProjectId, name: &str) -> Result<Project> {
        self.write(|db| {
            load(db, id)?;
            let name = free_name(db, name, Some(id))?;
            db.execute(
                "UPDATE projects SET name = ?2, name_key = ?3 WHERE id = ?1",
                params![id, name, key(name)],
            )?;
            load(db, id)
        })
    }

    /// Its folders, sessions and settings go too, even if a session is running.
    pub fn delete_project(&self, id: ProjectId) -> Result<()> {
        self.write(|db| {
            if db.execute("DELETE FROM projects WHERE id = ?1", [id])? == 0 {
                bail!(no_project(id));
            }
            Ok(())
        })
    }

    pub fn add_folder(&self, project: ProjectId, folder: &FolderSpec) -> Result<Project> {
        self.write(|db| {
            let current = load(db, project)?;
            insert_folders(db, project, &current.folders, std::slice::from_ref(folder))?;
            load(db, project)
        })
    }

    /// `primary` makes it the primary folder; false leaves it as it is.
    pub fn update_folder(&self, id: FolderId, alias: Option<&str>, primary: bool) -> Result<Project> {
        self.write(|db| {
            let project = load_by_folder(db, id)?;
            if let Some(alias) = alias {
                let alias = valid_alias(alias)?;
                if project.folders.iter().any(|f| f.id != id && key(&f.alias) == key(alias)) {
                    bail!(alias_taken(alias));
                }
                db.execute(
                    "UPDATE project_folders SET alias = ?2, alias_key = ?3 WHERE id = ?1",
                    params![id, alias, key(alias)],
                )?;
            }
            if primary {
                db.execute("UPDATE project_folders SET is_primary = 0 WHERE project = ?1", [project.id])?;
                db.execute("UPDATE project_folders SET is_primary = 1 WHERE id = ?1", [id])?;
            }
            load(db, project.id)
        })
    }

    /// Its ended sessions go too. If it was the primary folder, the first one
    /// left takes its place.
    pub fn remove_folder(&self, id: FolderId) -> Result<Project> {
        self.write(|db| {
            let project = load_by_folder(db, id)?;
            let folder = project.folders.iter().find(|f| f.id == id).context("the folder is gone")?;
            if project.folders.len() == 1 {
                bail!(
                    "\"{}\" is the only folder of project \"{}\"; add another one first, or delete the project",
                    folder.alias,
                    project.name
                );
            }
            let running: i64 = db.query_row(
                "SELECT count(*) FROM sessions WHERE folder = ?1 AND status = 'running'",
                [id],
                |r| r.get(0),
            )?;
            if running > 0 {
                bail!("folder \"{}\" has running sessions ({running}); end them first", folder.alias);
            }
            db.execute("DELETE FROM project_folders WHERE id = ?1", [id])?;
            if folder.primary {
                make_first_primary(db, project.id)?;
            }
            load(db, project.id)
        })
    }

    /// The project and folder a directory (absolute and canonical) belongs to.
    /// `project` is a name or an id; without it, the closest folder of any
    /// project decides.
    pub fn resolve(&self, directory: &Path, project: Option<&str>) -> Result<(Project, FolderId)> {
        let mut projects = self.projects()?;
        if let Some(wanted) = project {
            let wanted = wanted.trim();
            // Names first: a project may be called "2".
            let found = projects.iter().position(|p| key(&p.name) == key(wanted)).or_else(|| {
                let id = wanted.parse::<ProjectId>().ok()?;
                projects.iter().position(|p| p.id == id)
            });
            let Some(found) = found else {
                if projects.is_empty() {
                    bail!(
                        "there is no project \"{wanted}\"; create it with `bcode project new <name> <dir>...`"
                    );
                }
                bail!("there is no project \"{wanted}\"; the projects are {}", names(&projects));
            };
            let project = projects.swap_remove(found);
            let folder = closest(&project, directory).map(|(_, f)| f).or(project.primary());
            let folder = folder.context("the project has no folders")?.id;
            return Ok((project, folder));
        }

        let depth = |p: &Project| closest(p, directory).map(|(depth, _)| depth);
        let best = projects.iter().filter_map(depth).max();
        projects.retain(|p| best.is_some() && depth(p) == best);
        if projects.len() > 1 {
            bail!(
                "{} is in several projects: {}; choose one with `--project <name>`",
                directory.display(),
                names(&projects)
            );
        }
        let found = projects.pop().and_then(|p| closest(&p, directory).map(|(_, f)| f.id).map(|id| (p, id)));
        found.with_context(|| {
            format!(
                "{} is not in any project; create one with `bcode project new <name> <dir>...`",
                directory.display()
            )
        })
    }
}

/// The folder closest above `directory`, with its depth.
fn closest<'a>(project: &'a Project, directory: &Path) -> Option<(usize, &'a Folder)> {
    let above = project.folders.iter().filter(|f| directory.starts_with(&f.path));
    above.map(|f| (f.path.components().count(), f)).max_by_key(|(depth, _)| *depth)
}

fn names(projects: &[Project]) -> String {
    projects.iter().map(|p| format!("\"{}\"", p.name)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn no_project(id: ProjectId) -> String {
    format!("there is no project with id {id}")
}

fn alias_taken(alias: &str) -> String {
    format!("the project already has a folder with the alias \"{alias}\"; choose another alias")
}

/// How names and aliases are compared.
fn key(name: &str) -> String {
    name.to_lowercase()
}

const SELECT: &str = "SELECT id, name, created_at,
    (SELECT value FROM project_settings WHERE project = projects.id AND key = 'config') FROM projects";

fn load_all(db: &Connection) -> Result<Vec<Project>> {
    let mut projects = db
        .prepare_cached(&format!("{SELECT} ORDER BY id"))?
        .query_map([], read_project)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for project in &mut projects {
        project.folders = load_folders(db, project.id)?;
    }
    Ok(projects)
}

fn load(db: &Connection, id: ProjectId) -> Result<Project> {
    let project =
        db.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?.query_row([id], read_project).optional()?;
    let mut project = project.with_context(|| no_project(id))?;
    project.folders = load_folders(db, id)?;
    Ok(project)
}

fn load_by_folder(db: &Connection, id: FolderId) -> Result<Project> {
    let project =
        db.query_row("SELECT project FROM project_folders WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    load(db, project.with_context(|| format!("there is no folder with id {id}"))?)
}

fn read_project(row: &Row) -> rusqlite::Result<Project> {
    let config: Option<String> = row.get(3)?;
    // One that is damaged must not hide the project, and the usual one asks
    // for everything.
    let config = config.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    Ok(Project { id: row.get(0)?, name: row.get(1)?, folders: vec![], config, created_at: row.get(2)? })
}

fn load_folders(db: &Connection, project: ProjectId) -> Result<Vec<Folder>> {
    let mut query = db.prepare_cached(
        "SELECT id, alias, path, repo, is_primary FROM project_folders WHERE project = ?1 ORDER BY id",
    )?;
    let folders = query.query_map([project], |r| {
        Ok(Folder {
            id: r.get(0)?,
            alias: r.get(1)?,
            path: r.get::<_, String>(2)?.into(),
            repo: r.get::<_, Option<String>>(3)?.map(Into::into),
            primary: r.get(4)?,
        })
    })?;
    Ok(folders.collect::<rusqlite::Result<_>>()?)
}

/// The trimmed name, if no project other than `own` has it.
fn free_name<'a>(db: &Connection, name: &'a str, own: Option<ProjectId>) -> Result<&'a str> {
    let name = name.trim();
    if name.is_empty() {
        bail!("the project needs a name");
    }
    let taken: Option<(ProjectId, String)> = db
        .query_row("SELECT id, name FROM projects WHERE name_key = ?1", [key(name)], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    match taken {
        Some((id, taken)) if Some(id) != own => {
            bail!("there is already a project named \"{taken}\"; choose another name")
        }
        _ => Ok(name),
    }
}

fn insert_folders(
    db: &Connection,
    project: ProjectId,
    current: &[Folder],
    specs: &[FolderSpec],
) -> Result<()> {
    let mut paths: Vec<&Path> = current.iter().map(|f| f.path.as_path()).collect();
    let mut taken: Vec<String> = current.iter().map(|f| key(&f.alias)).collect();
    // All the explicit aliases go first, so that a derived one never takes
    // the alias given to a later folder.
    for spec in specs {
        if paths.contains(&spec.path.as_path()) {
            bail!("{} is already in the project", spec.path.display());
        }
        paths.push(&spec.path);
        if let Some(alias) = &spec.alias {
            let alias = valid_alias(alias)?;
            if taken.contains(&key(alias)) {
                bail!(alias_taken(alias));
            }
            taken.push(key(alias));
        }
    }
    for spec in specs {
        let alias = match &spec.alias {
            Some(alias) => valid_alias(alias)?.to_string(),
            None => {
                let alias = derive_alias(&spec.path, &taken);
                taken.push(key(&alias));
                alias
            }
        };
        let repo = spec.repo.as_deref().map(path_text).transpose()?;
        db.execute(
            "INSERT INTO project_folders (project, alias, alias_key, path, repo) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project, alias, key(&alias), path_text(&spec.path)?, repo],
        )?;
    }
    Ok(())
}

fn make_first_primary(db: &Connection, project: ProjectId) -> Result<()> {
    db.execute(
        "UPDATE project_folders SET is_primary = 1
         WHERE id = (SELECT min(id) FROM project_folders WHERE project = ?1)",
        [project],
    )?;
    Ok(())
}

fn alias_char(c: char) -> bool {
    // macOS may give accents as separate combining marks.
    c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '\u{300}'..='\u{36f}')
}

fn valid_alias(alias: &str) -> Result<&str> {
    let alias = alias.trim();
    // A leading dash would be read as an option in a command line.
    if alias.starts_with('-') || !alias.contains(char::is_alphanumeric) || !alias.chars().all(alias_char) {
        bail!(
            "\"{alias}\" can't be the alias of a folder; use letters, digits, \"-\", \"_\" and \".\", not starting with \"-\""
        );
    }
    Ok(alias)
}

fn derive_alias(path: &Path, taken: &[String]) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let words: Vec<_> = name.split(|c| !alias_char(c)).filter(|w| !w.is_empty()).collect();
    let mut base = words.join("-").trim_matches('-').to_string();
    if !base.contains(char::is_alphanumeric) {
        base = "folder".into();
    }
    let mut alias = base.clone();
    let mut n = 2;
    while taken.contains(&key(&alias)) {
        alias = format!("{base}-{n}");
        n += 1;
    }
    alias
}
