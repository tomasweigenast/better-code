//! Guards for large reads, writes outside working folders, and commit and PR text.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bc_agents::HOOKED_TOOLS;
use bc_domain::write_guard::{Verdict, target, verdict};
use bc_domain::{command_guard, guard, read_guard};
use bc_proto::{HookOutput, PlanRef, Project};
use serde_json::{Value, json};

use crate::Core;
use crate::git::{Base, repos};
use crate::messages::Reader;
use crate::sessions::{deny, tell};

use super::Folders;
use super::stage::named;

/// A real path, also of a file that does not exist yet.
fn real(path: &Path) -> PathBuf {
    let there = path.ancestors().find_map(|dir| Some((dir, dir.canonicalize().ok()?)));
    let Some((dir, real)) = there else { return path.to_owned() };
    path.strip_prefix(dir).map_or_else(|_| path.to_owned(), |rest| real.join(rest))
}

impl Core {
    pub(crate) fn denies_read(
        &self,
        project: &Project,
        of: Option<&PlanRef>,
        extra_root: Option<&Path>,
        payload: &Value,
    ) -> Option<String> {
        let max = project.config.read_guard?;
        let tool = payload["tool_name"].as_str()?;
        if !matches!(tool, "Read" | "Bash") {
            return None;
        }
        let cwd = Path::new(payload["cwd"].as_str().unwrap_or_default());
        let folders = of.and_then(|of| self.state().folders(of, project).ok());
        let mut roots: Vec<_> = match folders {
            Some(folders) => folders.own.into_iter().chain(folders.others).map(|(_, path)| path).collect(),
            None => project.folders.iter().map(|folder| folder.path.clone()).collect(),
        };
        roots.extend(extra_root.map(Path::to_path_buf));
        // Claude can report the real path of a folder registered by its symlink.
        let real: Vec<_> = roots.iter().filter_map(|root| root.canonicalize().ok()).collect();
        roots.extend(real);
        let roots: Vec<_> = roots.iter().map(PathBuf::as_path).collect();
        let files = read_guard::files(tool, &payload["tool_input"], cwd, &roots, max);
        let file = files.into_iter().find(|file| {
            file.is_file()
                && File::open(file).is_ok_and(|text| read_guard::is_long(BufReader::new(text), max))
        })?;
        let name = file.strip_prefix(cwd).unwrap_or(&file).to_string_lossy();
        self.prompts().render("hooks.read_guard", &[("file", &name), ("min_lines", &max.to_string())]).ok()
    }

    /// Why a tool cannot be used so, if it cannot. `of` is the part of a plan
    /// that whoever uses it works for.
    pub(crate) fn forbids(&self, project: &Project, of: Option<&PlanRef>, payload: &Value) -> Option<String> {
        self.forbids_in(project, || self.folders_of(project, of), payload)
    }

    /// If it is not known where somebody works, they work nowhere. None if
    /// they can work everywhere.
    fn folders_of(&self, project: &Project, of: Option<&PlanRef>) -> Option<Folders> {
        of.map(|of| self.state().folders(of, project).unwrap_or_default())
    }

    fn forbids_in(
        &self,
        project: &Project,
        folders: impl FnOnce() -> Option<Folders>,
        payload: &Value,
    ) -> Option<String> {
        let (tool, input) = (payload["tool_name"].as_str()?, &payload["tool_input"]);
        let cwd = Path::new(payload["cwd"].as_str().unwrap_or_default());
        if let Some(file) = target(tool, input, cwd) {
            return self.forbids_file(folders(), &file);
        }
        if tool != "Bash" || !project.config.guard {
            return None;
        }
        let command_guard::Texts { messages, branches, files } =
            command_guard::texts(input["command"].as_str()?);
        let read = |file: &String| {
            let file = match file.strip_prefix("~/") {
                Some(file) => std::env::home_dir()?.join(file),
                None => cwd.join(file),
            };
            std::fs::read_to_string(file).ok()
        };
        let mut messages = messages.into_iter().chain(files.iter().filter_map(read));
        let message = messages.find_map(|text| Some(guard::in_message(&text).into_iter().next()?.text));
        let (place, text) = match message {
            Some(text) => ("The message", text),
            None => {
                let mut traces = branches.iter().flat_map(|branch| guard::in_branch(branch));
                ("The branch name", traces.next()?.text)
            }
        };
        self.prompts().render("hooks.commit_guard", &[("place", place), ("text", &text)]).ok()
    }

    fn forbids_file(&self, folders: Option<Folders>, file: &Path) -> Option<String> {
        let own: Option<Vec<_>> =
            folders.as_ref().map(|folders| folders.own.iter().map(|(_, path)| path.clone()).collect());
        let real_own: Option<Vec<_>> = own.as_ref().map(|own| own.iter().map(|path| real(path)).collect());
        // What is ours is so by its name too, although it is a link to something else.
        let verdict = match verdict(file, &self.config.home, own.as_deref()) {
            Verdict::Ours => Verdict::Ours,
            _ => verdict(&real(file), &real(&self.config.home), real_own.as_deref()),
        };
        let list = match verdict {
            Verdict::Allowed => return None,
            Verdict::Ours => String::new(),
            Verdict::Outside => folders.map(|folders| Folders::list(&folders.own)).unwrap_or_default(),
        };
        let file = file.to_string_lossy();
        self.prompts().render("hooks.write_guard", &[("file", &file), ("folders", &list)]).ok()
    }

    /// Notes what the user's own files are before a command that mentions them.
    /// Nothing keeps a command of a stage from changing them, but it is told.
    fn watch_outside(&self, project: &Project, who: &str, payload: &Value) {
        let Some(command) = payload["tool_input"]["command"].as_str() else { return };
        let mentioned = |root: &Path| root.to_str().is_some_and(|root| command.contains(root));
        let git = self.git();
        let repos = repos(project).into_iter().filter(|repo| mentioned(&repo.root));
        let before: Vec<_> =
            repos.filter_map(|repo| Some((repo.root.clone(), git.base(&repo.root).ok()?))).collect();
        if !before.is_empty() {
            self.state().outside.insert(who.to_owned(), before);
        }
    }

    fn check_outside(self: &Arc<Self>, of: &PlanRef, who: &str) {
        let Some(before) = self.state().outside.remove(who) else { return };
        let (core, of) = (Arc::clone(self), of.clone());
        self.spawn(who, move |_, _| {
            let git = core.git();
            for (root, before) in before {
                let Ok(after) = git.base(&root) else { continue };
                if let Some(text) = difference(&root, &before, &after) {
                    core.warn(&mut core.state(), &of, &text);
                }
            }
        });
    }

    /// The part of a hook that is about who works for a plan: `who` is its
    /// session or its agent.
    pub(crate) fn stage_hook(
        self: &Arc<Self>,
        project: &Project,
        of: &PlanRef,
        who: &str,
        event: &str,
        payload: &Value,
    ) {
        if payload["tool_name"] != "Bash" {
            return;
        }
        match event {
            "PreToolUse" => self.watch_outside(project, who, payload),
            "PostToolUse" => self.check_outside(of, who),
            _ => {}
        }
    }

    /// A hook of an agent that runs Claude Code.
    pub(crate) fn agent_hook(
        self: &Arc<Self>,
        id: &str,
        event: &str,
        payload: &Value,
    ) -> anyhow::Result<HookOutput> {
        let agent = self.existing_agent(id)?;
        let project = self.store.project(agent.project)?;
        if event == "PreToolUse" {
            let (guards_writes, copy) = self
                .state()
                .work
                .get_mut(id)
                .map(|work| {
                    let tool = payload["tool_name"].as_str().unwrap_or_default();
                    work.hooked |= work.guards_writes && HOOKED_TOOLS.contains(&tool);
                    (work.guards_writes, work.read_copy.clone())
                })
                .unwrap_or_default();
            let merge = agent.role == "merge";
            let folders = || {
                if merge {
                    // A conflict can be anywhere in the repository.
                    Some(Folders { own: vec![(agent.title.clone(), agent.cwd.clone())], others: vec![] })
                } else {
                    self.folders_of(&project, agent.plan.as_ref())
                }
            };
            if guards_writes && let Some(reason) = self.forbids_in(&project, folders, payload) {
                return Ok(deny(&reason));
            }
            let extra_root = copy.as_deref().or_else(|| merge.then_some(agent.cwd.as_path()));
            if let Some(reason) = self.denies_read(&project, agent.plan.as_ref(), extra_root, payload) {
                return Ok(deny(&reason));
            }
            if guards_writes && let Some(of) = &agent.plan {
                self.stage_hook(&project, of, id, event, payload);
            }
            return Ok(HookOutput::default());
        }
        if let Some(of) = &agent.plan {
            self.stage_hook(&project, of, id, event, payload);
        }
        if !matches!(event, "PostToolUse" | "Stop") {
            return Ok(HookOutput::default());
        }
        let Some(mail) = self.mail_for(&mut self.state(), Reader::Agent(id)) else {
            return Ok(HookOutput::default());
        };
        Ok(match event {
            // It would end without reading it.
            "Stop" => HookOutput { stdout: Some(json!({"decision": "block", "reason": mail})) },
            _ => tell(event, &mail),
        })
    }
}

/// What to tell about a repository of the user that a command changed.
fn difference(root: &Path, before: &Base, after: &Base) -> Option<String> {
    let mut files: Vec<_> =
        after.changed.iter().filter(|(file, content)| before.changed.get(*file) != Some(content)).collect();
    files.extend(before.changed.iter().filter(|(file, _)| !after.changed.contains_key(*file)));
    let files: Vec<_> = files.into_iter().map(|(file, _)| file.clone()).collect();
    if before.head != after.head {
        return Some(format!("One of its commands made a commit in {}, which is yours.", root.display()));
    }
    (!files.is_empty()).then(|| {
        format!("One of its commands changed files of yours in {}: {}.", root.display(), named(&files))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_real_although_the_file_is_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        assert_eq!(real(&dir.path().join("a/b.rs")), home.join("a/b.rs"));
    }

    #[test]
    fn tells_what_a_command_changed() {
        let base = |head: &str, files: &[(&str, &str)]| Base {
            head: Some(head.into()),
            changed: files.iter().map(|(file, text)| ((*file).into(), (*text).into())).collect(),
        };
        let root = Path::new("/api");
        let before = base("1", &[("a", "x"), ("b", "x")]);
        assert_eq!(difference(root, &before, &before), None);
        let text = difference(root, &before, &base("1", &[("a", "y"), ("c", "x")])).unwrap();
        assert_eq!(text, "One of its commands changed files of yours in /api: a, c, b.");
        assert!(difference(root, &before, &base("2", &[])).unwrap().contains("made a commit"));
    }
}
