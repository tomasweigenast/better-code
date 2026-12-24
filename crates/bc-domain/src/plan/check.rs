//! What a plan cannot say.

use anyhow::{Context, Result, ensure};
use bc_proto::{CommitSpec, Executor, FinishKind, PlanSpec, StageKind, StageOptions, StageSpec, Trace};

use super::graph::waves;
use super::names::{is_taken, pr_branch, pr_title};
use super::stage::agent_of;
use crate::config::{check_checks, clean_checks, clean_choice, clean_text};
use crate::guard;

/// The names end up in branches and directories.
const NAME_MAX: usize = 64;
const PERMISSION_MODES: [&str; 7] =
    ["auto", "acceptEdits", "bypassPermissions", "dontAsk", "manual", "default", "plan"];

/// Leaves out what means nothing, and adds the steps of the end that others need.
pub(super) fn clean(spec: &mut PlanSpec) {
    for text in [&mut spec.name, &mut spec.title, &mut spec.description, &mut spec.merge.instructions] {
        trim(text);
    }
    let merge = &mut spec.merge;
    for text in
        [&mut spec.base, &mut merge.branch, &mut merge.pr_base, &mut merge.pr_title, &mut merge.pr_body]
    {
        clean_text(text);
    }
    merge.order.iter_mut().for_each(trim);
    for choice in [&mut spec.check_agents.review, &mut spec.check_agents.tests, &mut spec.conflict_agent] {
        clean_choice(choice);
    }
    clean_options(&mut spec.defaults);
    spec.stages.iter_mut().for_each(clean_stage);
    clean_finish(&mut spec.finish);
}

fn clean_stage(stage: &mut StageSpec) {
    for text in [&mut stage.id, &mut stage.title, &mut stage.prompt] {
        trim(text);
    }
    stage.folders.iter_mut().for_each(trim);
    stage.depends_on.iter_mut().for_each(trim);
    clean_text(&mut stage.commit.message);
    let messages = std::mem::take(&mut stage.commit.messages);
    let messages =
        messages.into_iter().map(|(alias, text)| (alias.trim().to_owned(), text.trim().to_owned()));
    stage.commit.messages = messages.collect();
    clean_options(&mut stage.options);
}

fn clean_options(options: &mut StageOptions) {
    clean_choice(&mut options.agent);
    clean_text(&mut options.permission_mode);
    clean_checks(options.checks.as_deref_mut().unwrap_or_default());
}

fn clean_finish(finish: &mut Vec<FinishKind>) {
    finish.retain(|kind| *kind != FinishKind::Integrate);
    if finish.contains(&FinishKind::Pr) {
        finish.push(FinishKind::Push);
    }
    if finish.contains(&FinishKind::Merge) {
        finish.push(FinishKind::Integrate);
    }
    finish.sort();
    finish.dedup();
}

fn trim(text: &mut String) {
    *text = text.trim().to_owned();
}

/// Everything that can be known without the project.
pub fn check(spec: &PlanSpec) -> Result<()> {
    ensure!(is_name(&spec.name), "\"{}\" cannot be the name of a plan: {}", spec.name, name_rules());
    ensure!(spec.max_parallel > 0, "max_parallel: at least one stage has to run");
    ensure!(!spec.stages.is_empty(), "it has no stages");
    if let Some(base) = &spec.base {
        ensure!(!base.starts_with('-'), "base: \"{base}\" cannot be a commit or a branch");
    }
    check_options(&spec.defaults).context("defaults")?;
    let mut ids: Vec<String> = vec![];
    for StageSpec { id, .. } in &spec.stages {
        ensure!(is_name(id), "\"{id}\" cannot be the id of a stage: {}", name_rules());
        // Their branches are files, and not every disk tells the case apart.
        let key = id.to_lowercase();
        ensure!(!ids.contains(&key), "two stages are called \"{id}\"");
        ids.push(key);
    }
    for stage in &spec.stages {
        check_stage(spec, stage).with_context(|| format!("stage {}", stage.id))?;
    }
    waves(spec)?;
    let order = &spec.merge.order;
    for (at, id) in order.iter().enumerate() {
        ensure!(spec.stage(id).is_some(), "merge.order: there is no stage \"{id}\"");
        ensure!(!order[..at].contains(id), "merge.order: \"{id}\" is there twice");
    }
    check_end(spec)
}

fn check_stage(spec: &PlanSpec, stage: &StageSpec) -> Result<()> {
    check_options(&stage.options)?;
    let (executor, agent) = agent_of(spec, stage);
    check_executor(executor, agent.backend.as_deref())?;
    for id in &stage.depends_on {
        ensure!(spec.stage(id).is_some(), "there is no stage \"{id}\" to depend on");
        ensure!(*id != stage.id, "it cannot depend on itself");
    }
    check_unique("folders", &stage.folders)?;
    check_commit(&stage.commit).context("commit")?;
    match stage.kind {
        StageKind::Task => {
            ensure!(!stage.prompt.trim().is_empty(), "it needs a prompt, or a prompt_file with some text");
        }
        StageKind::Checkpoint => {
            ensure!(!stage.depends_on.is_empty(), "a checkpoint needs depends_on: the stages that it checks");
            let checks = stage.options.checks.as_ref().or(spec.defaults.checks.as_ref());
            ensure!(checks.is_none_or(|checks| !checks.is_empty()), "a checkpoint needs checks");
        }
    }
    Ok(())
}

fn check_options(options: &StageOptions) -> Result<()> {
    if let Some(executor) = options.executor {
        check_executor(executor, options.agent.backend.as_deref())?;
    }
    if let Some(mode) = &options.permission_mode {
        ensure!(
            PERMISSION_MODES.contains(&mode.as_str()),
            "permission_mode cannot be \"{mode}\": use {}",
            PERMISSION_MODES.join(", ")
        );
    }
    let above = options.compact_above.unwrap_or_default();
    ensure!(above <= 100, "compact_above is a percentage: it cannot be {above}");
    check_checks(options.checks.as_deref().unwrap_or_default())
}

fn check_executor(executor: Executor, backend: Option<&str>) -> Result<()> {
    let backend = backend.unwrap_or("claude");
    ensure!(
        executor == Executor::Headless || backend == "claude",
        "a session is always claude: \"{backend}\" needs \"executor: headless\""
    );
    Ok(())
}

fn check_commit(commit: &CommitSpec) -> Result<()> {
    let aliases: Vec<_> = commit.messages.keys().cloned().collect();
    check_unique("messages", &aliases)?;
    for (alias, message) in &commit.messages {
        ensure!(!message.trim().is_empty(), "the message of \"{alias}\" is empty");
    }
    Ok(())
}

/// The names of folders, which are the same whatever their case is.
fn check_unique(place: &str, aliases: &[String]) -> Result<()> {
    let mut keys: Vec<String> = vec![];
    for alias in aliases {
        ensure!(!alias.trim().is_empty(), "{place}: the name of a folder is empty");
        let key = alias.to_lowercase();
        ensure!(!keys.contains(&key), "{place}: \"{alias}\" is there twice");
        keys.push(key);
    }
    Ok(())
}

/// The end of the plan, and the branches that it uses.
fn check_end(spec: &PlanSpec) -> Result<()> {
    use FinishKind::{Commit, Merge, Pr, Push};
    // Of a PR, which also pushes, it is better to say what the user asked for.
    for (kind, name) in [(Merge, "merge"), (Pr, "pr"), (Push, "push")] {
        ensure!(!spec.has(kind) || spec.has(Commit), "finish: {name} needs commit");
        ensure!(!spec.has(kind) || spec.has(Merge), "finish: {name} needs merge");
    }
    let dependent = spec.stages.iter().find(|stage| !stage.depends_on.is_empty());
    if let Some(stage) = dependent.filter(|_| !spec.has(Commit)) {
        let id = &stage.id;
        anyhow::bail!(
            "finish: without commit, stage {id} cannot depend on others: it would not see their work"
        );
    }
    for (name, branch) in [("branch", &spec.merge.branch), ("pr_base", &spec.merge.pr_base)] {
        let Some(branch) = branch else { continue };
        ensure!(is_branch(branch), "merge.{name}: \"{branch}\" cannot be a branch");
        ensure!(!is_taken(branch, spec), "merge.{name}: \"{branch}\" is for the stages: choose another one");
    }
    Ok(())
}

fn name_rules() -> String {
    format!(
        "use letters, digits, \".\", \"_\" and \"-\", at most {NAME_MAX}, starting with a letter or a digit"
    )
}

/// Whether it can be part of a branch and of a path.
fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= NAME_MAX
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && !name.contains("..")
        && !name.ends_with('.')
        && !name.to_lowercase().ends_with(".lock")
}

/// The rules of `git check-ref-format --branch`.
fn is_branch(name: &str) -> bool {
    let odd = |c: char| c.is_whitespace() || c.is_control() || "~^:?*[\\".contains(c);
    let part = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock");
    !name.contains(odd)
        && !name.contains("..")
        && !name.contains("@{")
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !["@", "HEAD"].contains(&name)
        && name.split('/').all(part)
}

/// What the plan would leave in the user's repositories that tells that
/// better-code or an AI was there, and where it says it.
pub fn traces(spec: &PlanSpec) -> Vec<(String, Trace)> {
    let mut found = vec![];
    let mut add = |place: String, traces: Vec<Trace>| {
        found.extend(traces.into_iter().map(|trace| (place.clone(), trace)));
    };
    for StageSpec { id, commit, .. } in &spec.stages {
        let message = commit.message.as_deref().unwrap_or_default();
        add(format!("stage {id}: commit.message"), guard::in_message(message));
        for (alias, message) in &commit.messages {
            add(format!("stage {id}: commit.messages.{alias}"), guard::in_message(message));
        }
    }
    let merge = &spec.merge;
    let pr = spec.has(FinishKind::Pr);
    match &merge.branch {
        Some(branch) => add("merge.branch".into(), guard::in_branch(branch)),
        None if pr => add("the branch of the PR".into(), guard::in_branch(&pr_branch(spec))),
        None => {}
    }
    match &merge.pr_title {
        Some(title) => add("merge.pr_title".into(), guard::in_message(title)),
        None if pr => add("the title of the PR".into(), guard::in_message(&pr_title(spec))),
        None => {}
    }
    add("merge.pr_body".into(), guard::in_message(merge.pr_body.as_deref().unwrap_or_default()));
    found
}

#[cfg(test)]
mod tests {
    use super::super::testing::{fails, spec};
    use super::*;

    const PLAN: &str = "name: x\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p, depends_on: [a]}\n";

    /// Why the plan is wrong after a change.
    fn wrong(change: impl FnOnce(&mut PlanSpec), why: &str) {
        let mut spec = spec(PLAN);
        change(&mut spec);
        clean(&mut spec);
        fails(check(&spec), why);
    }

    #[test]
    fn names_have_to_fit_in_a_branch() {
        for name in ["m9", "M9.1", "a_b-c", "1.10"] {
            assert!(is_name(name), "{name}");
        }
        for name in ["", ".a", "-a", "a..b", "a.", "a.lock", "a/b", "ñ", &"x".repeat(65)] {
            assert!(!is_name(name), "{name}");
        }
        wrong(|spec| spec.stages[1].id = "A".into(), "two stages are called \"A\"");
    }

    #[test]
    fn branches_have_to_be_valid() {
        for name in ["main", "feat/x", "release-1.2", "ñandú", "a@b"] {
            assert!(is_branch(name), "{name}");
        }
        for name in [
            "", "a b", "-x", "a..b", "a/", "/a", "a//b", "a.lock", "a.lock/b", ".a", "a/.b", "a~1", "a:b",
            "HEAD", "a@{1}",
        ] {
            assert!(!is_branch(name), "{name}");
        }
        wrong(|spec| spec.merge.branch = Some("wip/x-A".into()), "is for the stages");
        wrong(|spec| spec.merge.pr_base = Some("a b".into()), "merge.pr_base: \"a b\" cannot be a branch");
        wrong(|spec| spec.base = Some("--all".into()), "base: \"--all\" cannot be");
    }

    #[test]
    fn stages_that_cannot_run() {
        wrong(|spec| spec.max_parallel = 0, "at least one stage has to run");
        wrong(|spec| spec.stages[1].depends_on = vec!["b".into()], "stage b: it cannot depend on itself");
        wrong(|spec| spec.stages[0].prompt = " ".into(), "stage a: it needs a prompt");
        wrong(
            |spec| spec.stages[0].folders = vec!["api".into(), "API".into()],
            "folders: \"API\" is there twice",
        );
        wrong(|spec| spec.stages[0].folders = vec!["".into()], "the name of a folder is empty");
        wrong(|spec| spec.merge.order = vec!["a".into(), "a".into()], "merge.order: \"a\" is there twice");
        wrong(
            |spec| spec.defaults.permission_mode = Some("yolo".into()),
            "permission_mode cannot be \"yolo\"",
        );
        wrong(
            |spec| spec.stages[0].commit.messages = [("api".into(), " ".into())].into(),
            "stage a: commit: the message of \"api\" is empty",
        );
        let checkpoint = |checks| {
            move |spec: &mut PlanSpec| {
                spec.stages[1].kind = StageKind::Checkpoint;
                spec.defaults.checks = checks;
            }
        };
        wrong(checkpoint(Some(vec![])), "stage b: a checkpoint needs checks");
        let mut fine = spec(PLAN);
        checkpoint(None)(&mut fine);
        check(&fine).unwrap();
    }

    #[test]
    fn only_a_session_has_to_be_claude() {
        let defaults = |spec: &mut PlanSpec, executor, backend: &str| {
            spec.defaults.executor = executor;
            spec.defaults.agent.backend = Some(backend.into());
        };
        wrong(
            |spec| defaults(spec, Some(Executor::Session), "codex"),
            "defaults: a session is always claude",
        );
        // It is the one of the stages that are not sessions.
        let mut fine = spec(PLAN);
        defaults(&mut fine, None, "codex");
        check(&fine).unwrap();
        fine.stages[0].options.executor = Some(Executor::Headless);
        check(&fine).unwrap();
    }

    #[test]
    fn the_end_is_put_in_order() {
        use FinishKind::*;
        for (steps, clean) in [
            (vec![Clean, Pr, Commit, Merge], vec![Commit, Merge, Integrate, Push, Pr, Clean]),
            (vec![Commit, Integrate], vec![Commit]),
            (vec![Push, Push, Integrate, Merge], vec![Merge, Integrate, Push]),
        ] {
            let mut finish = steps;
            clean_finish(&mut finish);
            assert_eq!(finish, clean);
        }
    }

    #[test]
    fn tells_what_would_give_better_code_away() {
        let mut spec = spec(
            "name: better-code\nfinish: [commit, merge, pr]\nstages:\n\
             - {id: a, prompt: use better-code, commit: {message: 'fix: bcode note', messages: {api: 'feat: 🤖'}}}\n",
        );
        let places = |spec: &PlanSpec| traces(spec).into_iter().map(|(place, _)| place).collect::<Vec<_>>();
        assert_eq!(
            places(&spec),
            [
                "stage a: commit.message",
                "stage a: commit.messages.api",
                "the branch of the PR",
                "the title of the PR"
            ]
        );
        spec.merge.branch = Some("claude/x".into());
        spec.merge.pr_title = Some("fix: x".into());
        spec.merge.pr_body = Some("Generated with Claude".into());
        spec.stages[0].commit = CommitSpec::default();
        assert_eq!(places(&spec), ["merge.branch", "merge.pr_body"]);
        spec.merge = Default::default();
        spec.finish = vec![FinishKind::Commit];
        assert_eq!(places(&spec), [""; 0]);
    }
}
