//! The files that a plan is written in: `plan.yml` and the prompts that it
//! mentions. They are only read when it is checked or submitted.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use bc_domain::plan;
use bc_proto::{Origin, PlanSource, ProjectId};

use crate::Core;

const PLAN: &str = "plan.yml";
/// All the files of a plan are in memory while it is checked.
const FILE_MAX: usize = 4 << 20;

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.contains("..")
        && name.len() <= 100
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

impl Core {
    /// Where the files of the plans of a project are.
    pub(crate) fn plans_dir(&self, project: ProjectId) -> PathBuf {
        self.config.home.join("plans").join(project.to_string())
    }

    pub(super) fn plan_dir(&self, project: ProjectId, name: &str) -> Result<PathBuf> {
        ensure!(
            is_name(name),
            "\"{name}\" cannot be the name of a plan: use letters, digits, \".\", \"_\" and \"-\""
        );
        Ok(self.plans_dir(project).join(name))
    }

    pub(crate) fn plan_dir_of(&self, origin: &Origin, name: &str) -> Result<String> {
        Ok(self.plan_dir(self.caller(origin)?.project, name)?.display().to_string())
    }

    pub(crate) fn put_plan_file(&self, origin: &Origin, name: &str, file: &str, text: &str) -> Result<()> {
        self.not_an_agent(origin)?;
        let dir = self.plan_dir(self.caller(origin)?.project, name)?;
        ensure!(
            is_name(file),
            "\"{file}\" cannot be the name of a file of a plan: it goes without directories"
        );
        ensure!(text.len() <= FILE_MAX, "{file} is too big for a plan");
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        // Whoever reads it meanwhile finds all of it, the old or the new one.
        let mut new = tempfile::NamedTempFile::new_in(&dir)?;
        std::io::Write::write_all(&mut new, text.as_bytes())?;
        new.persist(dir.join(file)).with_context(|| format!("saving {file}"))?;
        Ok(())
    }

    /// `name` is also the id of a plan that was submitted.
    pub(crate) fn plan_file(&self, origin: &Origin, name: &str, file: &str) -> Result<String> {
        let path = self.plan_dir(self.caller(origin)?.project, name)?.join(file);
        ensure!(is_name(file), "a plan has no file {file}");
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let submitted = self.store.plan_source(name)?.filter(|_| file == PLAN);
                submitted
                    .with_context(|| format!("the plan {name} has no {file}: save it with `bcode plan put`"))
            }
            text => text.with_context(|| format!("reading {}", path.display())),
        }
    }

    pub(crate) fn plan_files(&self, origin: &Origin, name: &str) -> Result<Vec<String>> {
        let dir = self.plan_dir(self.caller(origin)?.project, name)?;
        let files = std::fs::read_dir(&dir).with_context(|| format!("there is no saved plan {name}"))?;
        let names = files.flatten().filter_map(|file| file.file_name().into_string().ok());
        let mut names: Vec<_> = names.filter(|name| is_name(name)).collect();
        names.sort_by_key(|name| (name != PLAN, name.clone()));
        Ok(names)
    }

    /// The text of a plan, with the files that it mentions.
    pub(super) fn plan_text(
        &self,
        origin: &Origin,
        source: PlanSource,
    ) -> Result<(String, BTreeMap<String, String>)> {
        match source {
            PlanSource::Text { plan, files } => Ok((plan, files)),
            PlanSource::Saved(name) => {
                let text = self.plan_file(origin, &name, PLAN)?;
                let files = plan::mentioned(&text)?.into_iter().map(|file| {
                    let text = self.plan_file(origin, &name, &file)?;
                    Ok((file, text))
                });
                let files = files.collect::<Result<_>>()?;
                Ok((text, files))
            }
        }
    }

    pub(super) fn remove_plan_files(&self, project: ProjectId, name: &str) -> Result<()> {
        let dir = self.plan_dir(project, name)?;
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::is_name;

    #[test]
    fn names_stay_in_their_directory() {
        assert!(is_name("m9") && is_name("plan.yml") && is_name("A-1_b.md"));
        assert!(!is_name("") && !is_name(".hidden") && !is_name("a/b") && !is_name("a..b") && !is_name("-x"));
    }
}
