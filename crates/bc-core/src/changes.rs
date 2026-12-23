//! What changed in a project, for the agents that read it: which files, their
//! patches in parts, and which ones each agent opened.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use bc_domain::diff::{PART_MAX, is_generated, parts, share};
use bc_proto::{Before, ChangedFile, DiffPart, FileChange, Origin, Reply, RepoChanges};

use crate::Core;
use crate::flow::{FlowState, Site};
use crate::git::{Changes, Repo};
use crate::notes::Caller;

/// What a brief for commit messages says at most: files and patches of all the
/// repositories, and the last commits of each one.
const BRIEF_FILES: usize = 200;
const BRIEF_PATCHES: usize = 24_000;
const BRIEF_COMMITS: usize = 8;
/// Of a changed line in a patch, more or less, and of what goes around.
const LINE: usize = 80;
const AROUND: usize = 400;

/// What an agent did that says how much it could check.
#[derive(Default)]
pub(crate) struct Trail {
    /// The parts of each file that it read, and how many there are.
    read: BTreeMap<String, (usize, BTreeSet<usize>)>,
    /// What it was not allowed to do.
    pub denied: Vec<String>,
}

impl Trail {
    fn saw(&mut self, part: &DiffPart) {
        let (parts, read) = self.read.entry(part.file.clone()).or_default();
        *parts = part.parts;
        read.insert(part.part);
    }

    /// Those that it did not read whole.
    pub fn unread(&self, mut files: Vec<String>) -> Vec<String> {
        files.retain(|file| self.read.get(file).is_none_or(|(parts, read)| read.len() < *parts));
        files
    }
}

/// How a file is called among the changes of all the repositories.
pub(crate) fn label(all: &[Repo], repo: &Repo, path: &str) -> String {
    if all.len() > 1 { format!("{}/{path}", repo.name) } else { path.to_owned() }
}

/// The changed file that somebody calls so: as it was listed, as in its
/// repository, or by its place.
fn find<'a>(
    all: &'a [Repo],
    changes: &[Changes],
    origin: &Origin,
    name: &str,
) -> Result<(usize, String, &'a Repo)> {
    let name = name.strip_prefix("./").unwrap_or(name);
    let place = origin.directory.join(name);
    let mut found: Vec<(usize, String)> = vec![];
    for (i, repo) in all.iter().enumerate() {
        let listed = name.strip_prefix(repo.name.as_str()).and_then(|rest| rest.strip_prefix('/'));
        let listed = listed.filter(|path| all.len() > 1 && changes[i].has(path));
        if let Some(path) = listed {
            return Ok((i, path.to_owned(), repo));
        }
        let placed = place.strip_prefix(&repo.root).ok().and_then(|path| path.to_str());
        let path = [Some(name), placed].into_iter().flatten().find(|path| changes[i].has(path));
        found.extend(path.map(|path| (i, path.to_owned())));
    }
    match &found[..] {
        [] => bail!("{name} is not one of the files that changed; see `bcode diff`"),
        [(i, path)] => Ok((*i, path.clone(), &all[*i])),
        _ => {
            let names: Vec<_> = found.iter().map(|(i, path)| label(all, &all[*i], path)).collect();
            bail!("which one? {}", names.join(", "))
        }
    }
}

impl Core {
    /// The files that changed, for whoever asks. If its session has a task,
    /// what was there before is known.
    pub(crate) fn project_changes(&self, origin: &Origin) -> Result<Reply> {
        let (flow, site) = self.site_of(origin)?;
        let look = self.look(&site.unguarded(), &flow, &BTreeMap::new());
        Ok(Reply::Changes { many: site.repos.len() > 1, repos: look.repos, problem: look.problem })
    }

    /// Where whoever asks works: a stage of a plan, by who it is or by where
    /// it is, or else the project.
    fn site_of(&self, origin: &Origin) -> Result<(FlowState, Site)> {
        let caller = self.caller(origin)?;
        let project = self.store.project(caller.project)?;
        let state = self.state();
        let flow = match (&caller.plan, &caller.session) {
            (Some(plan), _) => state.flows.get(&plan.flow()),
            (None, Some(session)) => state.flows.get(&session.id),
            (None, None) => None,
        };
        let flow = flow.filter(|flow| flow.flow().project == project.id).cloned();
        let flow = flow.unwrap_or_else(|| FlowState::none(project.id));
        let site = match &caller.plan {
            Some(plan) => state.plan_site(plan, project)?,
            None => Site::new(project),
        };
        Ok((flow, site))
    }

    pub(crate) fn read_changes(
        &self,
        origin: &Origin,
        files: &[String],
        part: Option<usize>,
    ) -> Result<Vec<DiffPart>> {
        ensure!(!files.is_empty(), "which file?");
        ensure!(part.is_none() || files.len() == 1, "a part is of a single file");
        let Caller { agent, .. } = self.caller(origin)?;
        let (_, Site { repos: all, .. }) = self.site_of(origin)?;
        let git = self.git();
        let changes = all.iter().map(|repo| {
            git.changes_since(&repo.root, repo.since.as_deref()).with_context(|| repo.name.clone())
        });
        let changes = changes.collect::<Result<Vec<_>>>()?;
        // A mistake in the last one must not come after a long wait.
        let found =
            files.iter().map(|file| find(&all, &changes, origin, file)).collect::<Result<Vec<_>>>()?;

        let wanted = part.unwrap_or(1);
        let (mut diff, mut size) = (vec![], 0);
        for (i, path, repo) in found {
            let mut all_parts = parts(&changes[i].patch(Some(&path))?);
            let (file, count) = (label(&all, repo, &path), all_parts.len());
            ensure!(
                (1..=count).contains(&wanted),
                "{file} has {count} part{}",
                if count == 1 { "" } else { "s" }
            );
            let text = all_parts.swap_remove(wanted - 1);
            size += text.len();
            if size > PART_MAX && !diff.is_empty() {
                break;
            }
            diff.push(DiffPart { file, text, part: wanted, parts: count });
        }
        let agent = agent.and_then(|agent| self.state().work.get(&agent.id).map(|work| work.trail.clone()));
        if let Some(trail) = agent {
            let mut trail = trail.lock();
            diff.iter().for_each(|part| trail.saw(part));
        }
        Ok(diff)
    }

    /// Asks for the messages of these repositories, with what is needed to
    /// write them: nobody has to read all of a big change for that.
    pub(crate) fn commit_brief(
        &self,
        all: &[Repo],
        changed: &[RepoChanges],
        flow: &FlowState,
    ) -> Result<String> {
        let prompts = self.prompts();
        let each = changed.len().max(1);
        let texts = changed.iter().map(|repo| {
            let known = all.iter().find(|known| known.root == repo.root).context("the repository is gone")?;
            let task: Vec<_> = repo.files.iter().filter(|file| file.before != Before::Yes).collect();
            let listed = task.iter().take(BRIEF_FILES / each).map(|file| line(file));
            let more = (task.len() + repo.more_files).saturating_sub(BRIEF_FILES / each);
            let files = listed.chain((more > 0).then(|| format!("- … {more} more"))).collect::<Vec<_>>();
            let titles = self.git().titles(&repo.root, BRIEF_COMMITS)?;
            let titles: Vec<_> = titles.iter().map(|title| format!("- {title}")).collect();
            let diff = self.excerpts(all, known, &task, BRIEF_PATCHES / each)?;
            let root = repo.root.to_string_lossy();
            prompts.render(
                "workflow.commit_repo",
                &[
                    ("name", &repo.name),
                    ("root", &root),
                    ("files", &files.join("\n")),
                    ("log", &titles.join("\n")),
                    ("diff", &diff),
                ],
            )
        });
        let texts = texts.collect::<Result<Vec<_>>>()?;
        let summary = flow.flow().summary.as_deref().unwrap_or_default();
        let request = flow.machine.request();
        let variables = [("repos", &*texts.join("\n\n")), ("prompt", &request), ("summary", summary)];
        prompts.render("workflow.commit_brief", &variables)
    }

    /// The patches of the files, each one cut to what it gets of `total`.
    fn excerpts(&self, all: &[Repo], repo: &Repo, files: &[&ChangedFile], total: usize) -> Result<String> {
        let tells = |file: &&&ChangedFile| file.change != FileChange::Deleted && !is_generated(&file.path);
        let sized = files.iter().filter(tells).filter_map(|file| {
            let lines = file.lines.map(|lines| lines.added + lines.removed).filter(|lines| *lines > 0)?;
            Some((&file.path, lines * LINE + AROUND))
        });
        let (paths, sizes): (Vec<_>, Vec<_>) = sized.unzip();
        let changes = self.git().changes(&repo.root)?;
        let mut excerpts = String::new();
        for (path, share) in paths.into_iter().zip(share(&sizes, total)).filter(|(_, share)| *share > 0) {
            let patch = changes.patch(Some(path))?;
            let mut left = share;
            let kept = patch.lines().take_while(|line| {
                let fits = line.len() < left;
                left = left.saturating_sub(line.len() + 1);
                fits
            });
            let kept: String = kept.flat_map(|line| [line, "\n"]).collect();
            excerpts.push_str(&kept);
            if kept.len() < patch.len() {
                excerpts.push_str(&format!("… `bcode diff {}`\n", label(all, repo, path)));
            }
        }
        Ok(excerpts)
    }
}

/// A file in a list.
fn line(file: &ChangedFile) -> String {
    let change = match file.change {
        FileChange::Added => 'A',
        FileChange::Modified => 'M',
        FileChange::Deleted => 'D',
    };
    let lines = file.lines.map_or(String::new(), |n| format!(" +{} -{}", n.added, n.removed));
    format!("- {change} {}{lines}", file.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_when_all_its_parts_are() {
        let mut trail = Trail::default();
        let part = |file: &str, part, parts| DiffPart { file: file.into(), text: String::new(), part, parts };
        trail.saw(&part("a", 1, 1));
        trail.saw(&part("b", 1, 2));
        trail.saw(&part("b", 1, 2));
        let files = || ["a", "b", "c"].map(str::to_owned).to_vec();
        assert_eq!(trail.unread(files()), ["b", "c"]);
        trail.saw(&part("b", 2, 2));
        assert_eq!(trail.unread(files()), ["c"]);
    }
}
