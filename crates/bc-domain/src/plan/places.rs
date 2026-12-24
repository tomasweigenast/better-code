//! Which folders and repositories a plan changes.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use bc_proto::{CommitSpec, FinishKind, PlanSpec, StageKind, StageSpec};

/// A folder of the project as it is now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub alias: String,
    pub primary: bool,
    pub path: PathBuf,
    /// None if it is not in one.
    pub repo: Option<PlaceRepo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceRepo {
    pub root: PathBuf,
    pub name: String,
}

/// Whether the folders of the stages exist and can be changed, and the
/// messages of the commits are for repositories that change.
pub fn check_places(spec: &PlanSpec, places: &[Place]) -> Result<()> {
    spec.stages.iter().try_for_each(|stage| check_stage_places(stage, places))
}

pub(super) fn check_stage_places(stage: &StageSpec, places: &[Place]) -> Result<()> {
    let check = || {
        let repos = folders(stage, places)?.into_iter().map(|place| can_change(stage, place));
        let repos = repos.collect::<Result<Vec<_>>>()?;
        check_messages(&stage.commit, &repos, places).context("commit.messages")
    };
    check().with_context(|| format!("stage {}", stage.id))
}

/// The ones where the stage works.
fn folders<'a>(stage: &StageSpec, places: &'a [Place]) -> Result<Vec<&'a Place>> {
    if stage.folders.is_empty() && stage.kind == StageKind::Task {
        return Ok(vec![primary(places).context("the project has no folders")?]);
    }
    stage.folders.iter().map(|alias| find(alias, places)).collect()
}

pub(super) fn primary(places: &[Place]) -> Option<&Place> {
    places.iter().find(|place| place.primary).or(places.first())
}

fn find<'a>(alias: &str, places: &'a [Place]) -> Result<&'a Place> {
    places.iter().find(|place| same(&place.alias, alias)).with_context(|| {
        let all: Vec<_> = places.iter().map(|place| place.alias.as_str()).collect();
        format!("there is no folder \"{alias}\" in the project: it has {}", all.join(", "))
    })
}

pub(super) fn same(alias: &str, other: &str) -> bool {
    alias.to_lowercase() == other.to_lowercase()
}

fn can_change<'a>(stage: &StageSpec, place: &'a Place) -> Result<&'a PlaceRepo> {
    let Place { alias, repo, .. } = place;
    if let Some(repo) = repo {
        return Ok(repo);
    }
    let otherwise = if stage.folders.is_empty() {
        "say in \"folders\" which other ones it changes"
    } else {
        "leave it out of \"folders\""
    };
    bail!(
        "the folder \"{alias}\" has no git repository, so stages can only read it: \
         run \"git init\" in it, or {otherwise}"
    )
}

fn check_messages(commit: &CommitSpec, repos: &[&PlaceRepo], places: &[Place]) -> Result<()> {
    let mut roots: Vec<&Path> = vec![];
    for alias in commit.messages.keys() {
        let place = find(alias, places)?;
        let repo =
            place.repo.as_ref().with_context(|| format!("the folder \"{alias}\" has no git repository"))?;
        ensure!(
            repos.iter().any(|other| other.root == repo.root),
            "the stage does not change the repository of \"{alias}\": add it to \"folders\""
        );
        ensure!(!roots.contains(&repo.root.as_path()), "the repository of \"{alias}\" has two messages");
        roots.push(&repo.root);
    }
    Ok(())
}

/// What the user should know before the plan starts.
pub fn notices(spec: &PlanSpec, places: &[Place]) -> Vec<String> {
    let mut notices = vec![];
    let read_only = places.iter().filter(|place| place.repo.is_none());
    let read_only: Vec<_> = read_only.map(|place| format!("\"{}\"", place.alias)).collect();
    if !read_only.is_empty() {
        let read_only = read_only.join(", ");
        notices.push(format!("Without a git repository, stages can only read these folders: {read_only}."));
    }
    let merge = &spec.merge;
    let of_the_pr = [&merge.branch, &merge.pr_base, &merge.pr_title, &merge.pr_body];
    if !spec.has(FinishKind::Pr) && of_the_pr.into_iter().any(Option::is_some) {
        notices.push(
            "The plan says how its pull request is, but \"pr\" is not in \"finish\": there is none.".into(),
        );
    }
    notices
}

/// The repositories of the folders that a stage declares, each one once, in
/// the order of the places. A checkpoint declares none unless it lists folders.
pub fn declared_repos<'a>(spec: &PlanSpec, stage: &str, places: &'a [Place]) -> Vec<&'a PlaceRepo> {
    let folders = spec.stage(stage).and_then(|stage| folders(stage, places).ok()).unwrap_or_default();
    let mut repos: Vec<&PlaceRepo> = vec![];
    for place in places.iter().filter(|place| folders.iter().any(|folder| folder.alias == place.alias)) {
        repos.extend(place.repo.as_ref().filter(|repo| repos.iter().all(|other| other.root != repo.root)));
    }
    repos
}

/// The message that the plan gives for a repository.
pub fn message_for<'a>(commit: &'a CommitSpec, root: &Path, places: &[Place]) -> Option<&'a str> {
    let is_of = |alias: &str| {
        let place = places.iter().find(|place| same(&place.alias, alias));
        place.and_then(|place| place.repo.as_ref()).is_some_and(|repo| repo.root == root)
    };
    let own = commit.messages.iter().find(|(alias, _)| is_of(alias)).map(|(_, message)| message);
    own.or(commit.message.as_ref()).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{fails, places, spec};
    use super::*;

    fn stage(more: &str) -> PlanSpec {
        spec(&format!(
            "name: x\nstages:\n- {{id: a, prompt: p, {more}}}\n- {{id: gate, kind: checkpoint, depends_on: [a]}}\n"
        ))
    }

    #[test]
    fn stages_work_where_there_is_git() {
        let places = places();
        for fine in [
            "",
            "folders: [WEB, lib]",
            "commit: {messages: {api: x}}",
            "commit: {messages: {Lib: x}}",
            "folders: [web, api], commit: {messages: {web: x, api: y}}",
        ] {
            check_places(&stage(fine), &places).unwrap_or_else(|error| panic!("{fine}: {error:#}"));
        }
        for (bad, why) in [
            (
                "folders: [nope]",
                "stage a: there is no folder \"nope\" in the project: it has web, api, lib, docs",
            ),
            ("folders: [api, docs]", "run \"git init\" in it, or leave it out"),
            ("commit: {messages: {nope: x}}", "stage a: commit.messages: there is no folder \"nope\""),
            ("commit: {messages: {docs: x}}", "the folder \"docs\" has no git repository"),
            ("commit: {messages: {web: x}}", "the stage does not change the repository of \"web\""),
            ("commit: {messages: {api: x, lib: y}}", "the repository of \"lib\" has two messages"),
        ] {
            fails(check_places(&stage(bad), &places), why);
        }
    }

    #[test]
    fn the_primary_folder_needs_git_if_a_stage_does_not_say_another_one() {
        let mut places = places();
        places[1].repo = None;
        fails(check_places(&stage(""), &places), "say in \"folders\" which other ones it changes");
        check_places(&stage("folders: [web]"), &places).unwrap();
        fails(check_places(&stage(""), &[]), "the project has no folders");
    }

    #[test]
    fn a_checkpoint_only_changes_the_folders_that_it_lists() {
        let mut spec = stage("");
        let places = places();
        let names = |spec: &PlanSpec, stage: &str| {
            declared_repos(spec, stage, &places).iter().map(|repo| repo.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&spec, "a"), ["back"]);
        assert_eq!(names(&spec, "gate"), [""; 0]);
        assert_eq!(names(&spec, "nope"), [""; 0]);
        spec.stages[1].folders = vec!["docs".into()];
        fails(check_places(&spec, &places), "stage gate: the folder \"docs\"");
        spec.stages[1].folders = vec!["Lib".into(), "api".into(), "web".into()];
        assert_eq!(names(&spec, "gate"), ["web", "back"]);
    }

    #[test]
    fn each_repository_can_have_its_message() {
        let places = places();
        let commit =
            |text: &str| stage(&format!("folders: [web, api], commit: {text}")).stages[0].commit.clone();
        let both = commit("{message: all, messages: {LIB: back}}");
        assert_eq!(message_for(&both, Path::new("/w/back"), &places), Some("back"));
        assert_eq!(message_for(&both, Path::new("/w/web"), &places), Some("all"));
        let one = commit("{messages: {api: back}}");
        assert_eq!(message_for(&one, Path::new("/w/web"), &places), None);
    }

    #[test]
    fn what_the_user_should_know() {
        let places = places();
        assert_eq!(
            notices(&stage(""), &places),
            ["Without a git repository, stages can only read these folders: \"docs\"."]
        );
        let mut spec = stage("");
        spec.merge.pr_title = Some("x".into());
        assert_eq!(notices(&spec, &places[..3]).len(), 1);
        spec.finish.push(FinishKind::Pr);
        assert_eq!(notices(&spec, &places[..3]), [""; 0]);
    }
}
