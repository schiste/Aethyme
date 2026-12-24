//! Loading and applying overrides.

use super::*;

pub(in crate::onboarding) fn load_overrides_from_text(text: &str) -> Value {
    let Ok(mut payload) = pyjson::loads(text) else {
        return invalid_override();
    };
    let Some(entries) = payload.as_object() else {
        return invalid_override();
    };
    if !unknown_override_errors(entries).is_empty() {
        return invalid_override();
    }
    payload.set("_source", Value::str(ONBOARDING_OVERRIDE_PATH));
    payload
}

pub fn load_overrides(repo_path: &Path) -> Value {
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    if !override_path.exists() {
        return Value::object();
    }
    let Ok(text) = std::fs::read_to_string(&override_path) else {
        return invalid_override();
    };
    load_overrides_from_text(&text)
}

pub(in crate::onboarding) fn apply_overrides(
    artifact: &mut Value,
    overrides: &Value,
) -> Result<(), String> {
    if let Some(Value::Object(repo_overrides)) = overrides.get("repo") {
        let repo_overrides = repo_overrides.clone();
        let repo = artifact.get("repo").cloned().ok_or("KeyError: 'repo'")?;
        let mut repo = repo;
        for (key, value) in &repo_overrides {
            if !matches!(value, Value::Null) {
                repo.set(key, value.clone());
            }
        }
        artifact.set("repo", repo);
    }

    if let Some(Value::Object(summon_overrides)) = overrides.get("summon") {
        let summon_overrides = summon_overrides.clone();
        let summon = artifact
            .get("summon")
            .cloned()
            .ok_or("KeyError: 'summon'")?;
        let mut summon = summon;
        for (key, value) in &summon_overrides {
            if !matches!(value, Value::Null) {
                summon.set(key, value.clone());
            }
        }
        artifact.set("summon", summon);
    }

    for key in [
        "workspaces",
        "commands",
        "areas",
        "entrypoints",
        "caution_zones",
        "generated_paths",
        "dangerous_paths",
        "navigation_recipes",
    ] {
        if let Some(value @ Value::Array(_)) = overrides.get(key) {
            artifact.set(key, value.clone());
        }
    }
    if let Some(value @ Value::Object(_)) = overrides.get("primary_workspace") {
        artifact.set("primary_workspace", value.clone());
    }
    if let Some(Value::Array(entrypoints)) = artifact.get("entrypoints") {
        artifact.set("primary_entrypoints", primary_entrypoints_map(entrypoints));
    }
    if overrides.get("commands").is_some() {
        if let Some(Value::Array(commands)) = artifact.get("commands") {
            artifact.set("primary_commands", primary_commands_map(commands, None));
        }
    }

    if let Some(notes @ Value::Array(_)) = overrides.get("notes") {
        artifact.set("notes", notes.clone());
    }
    Ok(())
}
