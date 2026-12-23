//! The text of a `plan.yml`.

use anyhow::{Context, Result};
use serde::Deserialize;

/// The files that a plan mentions, each one once: their text has to come with it.
pub fn mentioned(text: &str) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Plan {
        #[serde(default)]
        stages: Vec<Stage>,
    }
    #[derive(Deserialize)]
    struct Stage {
        prompt_file: Option<String>,
    }
    let plan: Plan = serde_saphyr::from_str(text).context("it is not a valid plan")?;
    let mut files: Vec<String> = vec![];
    for file in plan.stages.into_iter().filter_map(|stage| stage.prompt_file) {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_that_a_plan_mentions() {
        let plan = "name: m9\nstages:\n  - {id: a, prompt_file: a.md}\n  - {id: b, prompt: x, z: [1]}\n  - {id: c, prompt_file: a.md}\n";
        assert_eq!(mentioned(plan).unwrap(), ["a.md"]);
        assert_eq!(mentioned("name: m9").unwrap(), [""; 0]);
        assert!(mentioned("stages: [").is_err());
    }
}
