//! What the user may change for all projects, checked without I/O.

use anyhow::{Result, anyhow, bail, ensure};
use bc_proto::{AgentChoice, ProjectConfig, Settings};
use serde_json::Value;

/// A week: longer than that is not an idle agent but a forgotten one.
pub const AGENT_IDLE_MINUTES_MAX: u32 = 7 * 24 * 60;
/// Ten years.
pub const RETENTION_DAYS_MAX: u32 = 3650;
const MODEL_MAX: usize = 64;

/// `current` with what `changes` says. Objects are merged, anything else takes
/// the place of what there was. Unknown fields and wrong values are refused,
/// and nothing is changed then.
pub fn merge(current: &Settings, changes: &Value) -> Result<Settings> {
    ensure!(changes.is_object(), "the changes must be an object, such as {{\"telemetry\": false}}");
    let mut value = serde_json::to_value(current)?;
    merge_into(&mut value, changes);
    serde_json::from_value(value).map_err(|e| anyhow!("{e}"))
}

fn merge_into(into: &mut Value, changes: &Value) {
    match (into, changes) {
        (Value::Object(into), Value::Object(changes)) => {
            for (name, value) in changes {
                merge_into(into.entry(name.clone()).or_insert(Value::Null), value);
            }
        }
        (slot, value) => *slot = value.clone(),
    }
}

/// Whether `settings` can be used, given the names of the backends that exist.
pub fn validate(settings: &Settings, backends: &[String]) -> Result<()> {
    ensure!(
        settings.agent_idle_minutes <= AGENT_IDLE_MINUTES_MAX,
        "agent_idle_minutes is at most {AGENT_IDLE_MINUTES_MAX} (a week); 0 keeps agents for ever"
    );
    let retention = settings.retention;
    for (name, days) in [("log_days", retention.log_days), ("transcript_days", retention.transcript_days)] {
        ensure!(
            days <= RETENTION_DAYS_MAX,
            "retention.{name} is at most {RETENTION_DAYS_MAX} days; 0 keeps it for ever"
        );
    }
    let memory = &settings.memory;
    ensure!(
        backends.contains(&memory.backend),
        "memory.backend \"{}\" is not a backend: add it, or use one of: {}",
        memory.backend,
        backends.join(", ")
    );
    ensure!(
        valid_model(&memory.model),
        "memory.model \"{}\" is not a model name: letters, digits and \". _ : / -\", at most {MODEL_MAX}",
        memory.model
    );
    Ok(())
}

/// What a model may be called: `^[A-Za-z0-9][A-Za-z0-9._:/-]{0,63}$`.
pub fn valid_model(model: &str) -> bool {
    let mut chars = model.chars();
    let first = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    first && model.len() <= MODEL_MAX && chars.all(|c| c.is_ascii_alphanumeric() || "._:/-".contains(c))
}

/// Whether a backend is needed by the settings, and why it cannot go.
/// Whether a workflow sends some of its agents to this backend.
pub fn config_uses(config: &ProjectConfig, backend: &str) -> bool {
    let uses = |choice: &AgentChoice| choice.backend.as_deref() == Some(backend);
    uses(&config.writer) || config.checks.iter().flatten().any(|step| uses(&step.choice))
}

pub fn needed_by(settings: &Settings, backend: &str) -> Result<()> {
    if settings.memory.backend == backend {
        bail!("memory uses {backend}: change the memory backend first");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names() -> Vec<String> {
        vec!["claude".into(), "codex".into()]
    }

    #[test]
    fn changes_are_merged_into_what_there_is() {
        let base = Settings::default();
        let changed = merge(&base, &json!({"retention": {"log_days": 5}, "telemetry": false})).unwrap();
        assert_eq!(changed.retention.log_days, 5);
        assert_eq!(changed.retention.transcript_days, base.retention.transcript_days);
        assert!(!changed.telemetry);
        assert_eq!(changed.memory, base.memory);
        assert_eq!(merge(&base, &json!({})).unwrap(), base);
    }

    #[test]
    fn unknown_fields_and_wrong_values_are_refused() {
        let base = Settings::default();
        for wrong in [
            json!({"nope": 1}),
            json!({"retention": {"nope": 1}}),
            json!({"telemetry": "yes"}),
            json!({"agent_idle_minutes": -1}),
            json!({"agent_idle_minutes": 1.5}),
            json!({"retention": null}),
            json!([]),
        ] {
            assert!(merge(&base, &wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn values_have_sensible_maximums() {
        let base = Settings::default();
        let check = |changes| validate(&merge(&base, &changes).unwrap(), &names()).map_err(|e| e.to_string());
        assert!(check(json!({"agent_idle_minutes": AGENT_IDLE_MINUTES_MAX})).is_ok());
        assert!(
            check(json!({"agent_idle_minutes": AGENT_IDLE_MINUTES_MAX + 1})).unwrap_err().contains("a week")
        );
        assert!(check(json!({"retention": {"log_days": RETENTION_DAYS_MAX + 1}})).is_err());
        assert!(check(json!({"retention": {"transcript_days": 0}})).is_ok());
    }

    #[test]
    fn a_workflow_uses_a_backend_by_its_writer_or_a_check() {
        let mut config = ProjectConfig::default();
        assert!(!config_uses(&config, "shop"));
        config.checks[1][0].choice.backend = Some("shop".into());
        assert!(config_uses(&config, "shop"));
        config.checks[1][0].choice.backend = None;
        config.writer.backend = Some("shop".into());
        assert!(config_uses(&config, "shop") && !config_uses(&config, "claude"));
    }

    #[test]
    fn memory_uses_a_backend_that_exists_and_a_model_name() {
        let base = Settings::default();
        let with = |memory: Value| {
            let changes = json!({"memory": memory});
            validate(&merge(&base, &changes).unwrap(), &names()).map_err(|e| e.to_string())
        };
        assert!(with(json!({"backend": "codex", "model": "gpt-5.1"})).is_ok());
        assert!(with(json!({"backend": "no-such"})).unwrap_err().contains("not a backend"));
        for bad in ["", " x", "-x", "bad model!", &"a".repeat(65)] {
            assert!(with(json!({"model": bad})).is_err(), "{bad:?}");
        }
        assert!(valid_model(&"a".repeat(64)));
        assert!(needed_by(&base, "codex").is_ok());
        assert!(needed_by(&base, "claude").unwrap_err().to_string().contains("memory uses claude"));
    }
}
