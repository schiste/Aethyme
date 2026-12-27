//! Telemetry recorded about one generation.

use super::*;

pub(in crate::onboarding) fn generation_telemetry(artifact: &Value, overrides: &Value) -> Value {
    let count = |key: &str| -> i128 {
        artifact
            .get(key)
            .and_then(Value::as_array)
            .map(|items| items.len() as i128)
            .unwrap_or(0)
    };
    obj(vec![
        (
            "sections",
            str_list(&[
                "repo",
                "workspaces",
                "primary_workspace",
                "commands",
                "areas",
                "entrypoints",
                "caution_zones",
                "generated_paths",
                "dangerous_paths",
                "navigation_recipes",
                "summon",
                "freshness",
            ]),
        ),
        (
            "counts",
            obj(vec![
                ("workspaces", Value::Int(count("workspaces"))),
                ("commands", Value::Int(count("commands"))),
                ("areas", Value::Int(count("areas"))),
                ("entrypoints", Value::Int(count("entrypoints"))),
                ("caution_zones", Value::Int(count("caution_zones"))),
                ("generated_paths", Value::Int(count("generated_paths"))),
                ("dangerous_paths", Value::Int(count("dangerous_paths"))),
                (
                    "navigation_recipes",
                    Value::Int(count("navigation_recipes")),
                ),
                ("notes", Value::Int(count("notes"))),
            ]),
        ),
        ("overrides_applied", Value::Bool(overrides.truthy())),
        (
            "override_source",
            overrides.get("_source").cloned().unwrap_or(Value::Null),
        ),
        (
            "override_invalid",
            Value::Bool(
                overrides
                    .get("_invalid_override")
                    .map(Value::truthy)
                    .unwrap_or(false),
            ),
        ),
    ])
}
