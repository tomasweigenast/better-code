//! What a project can ask of the workflow.

use anyhow::{Result, ensure};
use bc_proto::{AgentChoice, ProjectConfig, Step, StepKind};

const NAME_MAX: usize = 40;

/// The settings without what means nothing, or why they cannot be used.
pub fn check(mut config: ProjectConfig) -> Result<ProjectConfig> {
    let above = config.compact_above.unwrap_or_default();
    ensure!(above <= 100, "compact_above is a percentage: from 0 to 100");
    ensure!(config.read_guard != Some(0), "read_guard needs at least one line; null turns it off");
    clean_choice(&mut config.writer);
    clean_checks(&mut config.checks);
    check_checks(&config.checks)?;
    Ok(config)
}

pub(crate) fn clean_checks(checks: &mut [Vec<Step>]) {
    checks.iter_mut().flatten().for_each(clean);
}

/// Whether these checks can run. They have to be clean.
pub(crate) fn check_checks(checks: &[Vec<Step>]) -> Result<()> {
    let mut names: Vec<String> = vec![];
    for group in checks {
        ensure!(!group.is_empty(), "a group of checks is empty");
        for step in group {
            let name = &step.name;
            ensure!(
                is_name(name),
                "\"{name}\" cannot be the name of a check: use letters, digits, spaces, \".\", \"_\" and \"-\", \
                 at most {NAME_MAX}, starting with a letter or a digit"
            );
            let key = name.to_lowercase();
            ensure!(!names.contains(&key), "two checks are called \"{name}\"");
            names.push(key);
            ensure!(
                step.kind != StepKind::Custom || !step.prompt.is_empty(),
                "the check \"{name}\" needs a prompt that says what to do"
            );
        }
    }
    Ok(())
}

fn clean(step: &mut Step) {
    step.name = step.name.trim().to_owned();
    if step.name.is_empty() {
        step.name = Step::new(step.kind).name;
    }
    step.prompt = step.prompt.trim().to_owned();
    if step.kind != StepKind::Custom {
        // They have their own.
        step.prompt.clear();
        step.edits = false;
    }
    clean_choice(&mut step.choice);
}

pub(crate) fn clean_choice(choice: &mut AgentChoice) {
    let AgentChoice { backend, model, effort } = choice;
    for text in [backend, model, effort] {
        clean_text(text);
    }
}

/// An empty text is the same as none.
pub(crate) fn clean_text(text: &mut Option<String>) {
    *text = text.take().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= NAME_MAX
        && name.chars().all(|c| c.is_ascii_alphanumeric() || " ._-".contains(c))
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;

    fn checked(config: serde_json::Value) -> Result<ProjectConfig> {
        check(from_value(config)?)
    }

    fn fails(config: serde_json::Value, with: &str) {
        let error = format!("{:#}", checked(config.clone()).expect_err(&config.to_string()));
        assert!(error.contains(with), "{error:?} does not say {with:?}");
    }

    /// TestConfigDefaultsAndOverride of the Go version.
    #[test]
    fn defaults_and_overrides() {
        let config = checked(json!({})).unwrap();
        assert_eq!(config, ProjectConfig::default());
        assert!(!config.auto_approve);
        assert_eq!((config.checks.len(), config.max_rounds), (2, 2));

        let review = json!([[{"name": "review", "kind": "review"}]]);
        let config = checked(json!({"checks": review, "auto_approve": true, "max_rounds": 1})).unwrap();
        assert!(config.auto_approve && config.commit && config.clear && config.next);
        assert_eq!((config.checks.len(), config.max_rounds), (1, 1));

        fails(json!({"checks": [[{"name": "lint", "kind": "lint"}]]}), "unknown variant");
        fails(json!({"auto_approve": "maybe"}), "invalid type");
        fails(json!({"push": true}), "unknown field");
        fails(json!({"nope": 1}), "unknown field");
        fails(json!({"max_rounds": -1}), "invalid value");
        fails(json!({"compact_above": 101}), "from 0 to 100");
        fails(json!({"read_guard": 0}), "at least one line");
    }

    /// TestGroupYAMLShorthand of the Go version, without the YAML.
    #[test]
    fn groups_of_checks() {
        let config = checked(json!({"checks": [
            [{"name": "", "kind": "review", "prompt": "not used", "edits": true}],
            [{"name": "tests", "kind": "tests"},
             {"name": " perf ", "kind": "custom", "prompt": " look at it ", "choice": {"model": " ", "effort": "low "}}],
        ]}))
        .unwrap();
        assert_eq!(config.checks[0], [Step::new(StepKind::Review)]);
        let perf = &config.checks[1][1];
        assert_eq!((perf.name.as_str(), perf.prompt.as_str()), ("perf", "look at it"));
        assert_eq!((&perf.choice.model, perf.choice.effort.as_deref()), (&None, Some("low")));

        let one = |step: serde_json::Value| json!({"checks": [[step]]});
        fails(one(json!({"name": "x", "kind": "custom"})), "needs a prompt");
        fails(one(json!({"name": "", "kind": "custom", "prompt": "p"})), "cannot be the name");
        fails(one(json!({"name": "-x", "kind": "review"})), "cannot be the name");
        fails(one(json!({"name": "a/b", "kind": "review"})), "cannot be the name");
        fails(one(json!({"name": "x".repeat(41), "kind": "review"})), "cannot be the name");
        let review = json!({"name": "review", "kind": "review"});
        let again = json!({"name": "Review", "kind": "review"});
        fails(json!({"checks": [[review], [again]]}), "two checks are called");
        fails(json!({"checks": [[]]}), "is empty");
        assert_eq!(checked(json!({"checks": []})).unwrap().checks, Vec::<Vec<Step>>::new());
    }
}
