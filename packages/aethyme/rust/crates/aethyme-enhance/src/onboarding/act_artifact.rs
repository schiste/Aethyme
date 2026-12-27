//! Building the act starter artifact.

use super::*;

/// Build a deterministic Act starter artifact from onboarding facts.
pub fn build_act_starter_artifact(onboarding_artifact: &Value) -> Result<Value, String> {
    validate_onboarding_schema(onboarding_artifact)?;
    let repo = req(onboarding_artifact, "repo")?;
    let empty = Value::Array(vec![]);
    let empty_obj = Value::object();
    let commands = onboarding_artifact.get("commands").unwrap_or(&empty);
    let primary_commands = onboarding_artifact
        .get("primary_commands")
        .unwrap_or(&empty_obj);
    let entrypoints = onboarding_artifact.get("entrypoints").unwrap_or(&empty);
    let primary_entrypoints = onboarding_artifact
        .get("primary_entrypoints")
        .unwrap_or(&empty_obj);
    let caution_zones = onboarding_artifact.get("caution_zones").unwrap_or(&empty);

    // `primary.get(label) or _first_command_of_kind(...)` — Python `or`
    // falls through on falsy (None / "").
    let primary_or_first = |label: &str, kind: &str| -> Result<Value, String> {
        if let Some(value) = primary_commands.get(label) {
            if value.truthy() {
                return Ok(value.clone());
            }
        }
        if let Some(found) = first_command_of_kind(commands, kind)? {
            return Ok(found);
        }
        Ok(Value::Null)
    };

    let entrypoints_slice = |limit: usize| -> Value {
        match entrypoints.as_array() {
            Some(items) => Value::Array(items.iter().take(limit).cloned().collect()),
            None => entrypoints.clone(),
        }
    };
    let caution_slice = match caution_zones.as_array() {
        Some(items) => Value::Array(items.iter().take(5).cloned().collect()),
        None => caution_zones.clone(),
    };
    let len_of = |value: &Value| -> i128 {
        match value {
            Value::Array(items) => items.len() as i128,
            Value::Object(entries) => entries.len() as i128,
            _ => 0,
        }
    };

    Ok(obj(vec![
        ("schema_version", Value::str("aethyme-act-starter-v1")),
        (
            "repo",
            obj(vec![
                ("name", req(repo, "name")?.clone()),
                ("kind", req(repo, "kind")?.clone()),
            ]),
        ),
        ("recommended_mode", Value::str("repo-act")),
        (
            "starter_checklists",
            obj(vec![
                (
                    "debugging",
                    str_list(&[
                        "Load repo-onboarding first if the repository or area is unfamiliar.",
                        "Run Aethyme Explore on the user task before broad manual search.",
                        "Verify answer candidates before concluding when trust_policy is not answer-safe.",
                        "Identify the nearest fast test or validation command before editing.",
                        "Inspect caution zones before changing generated or vendored areas.",
                    ]),
                ),
                (
                    "change_validation",
                    str_list(&[
                        "Run the fastest relevant test command first.",
                        "Check likely entrypoints and impacted callers before finishing.",
                        "Re-run lint/build only after the focused validation passes.",
                        "Document any override-based maintainer note that affected the change plan.",
                    ]),
                ),
            ]),
        ),
        (
            "commands",
            obj(vec![
                ("fast_test", primary_or_first("fast_test", "test")?),
                // Python: direct `.get("full_test")` with no truthiness
                // fallback — a falsy-but-present value passes through.
                (
                    "full_test",
                    primary_commands
                        .get("full_test")
                        .cloned()
                        .unwrap_or(Value::Null),
                ),
                ("lint", primary_or_first("lint", "lint")?),
                ("build", primary_or_first("build", "build")?),
                ("dev", primary_or_first("dev", "dev")?),
            ]),
        ),
        ("entrypoints", entrypoints_slice(3)),
        ("primary_entrypoints", primary_entrypoints.clone()),
        ("caution_zones", caution_slice),
        (
            "telemetry",
            obj(vec![
                ("derived_from", Value::str(ONBOARDING_JSON_PATH)),
                ("entrypoint_count", Value::Int(len_of(entrypoints))),
                (
                    "primary_entrypoint_count",
                    Value::Int(len_of(primary_entrypoints)),
                ),
                ("caution_zone_count", Value::Int(len_of(caution_zones))),
            ]),
        ),
    ]))
}
