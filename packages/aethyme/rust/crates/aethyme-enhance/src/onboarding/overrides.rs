//! Validating an onboarding override file.

use super::*;

mod load;
mod template;

pub(in crate::onboarding) use load::apply_overrides;
pub use load::load_overrides;
pub(in crate::onboarding) use load::load_overrides_from_text;
pub use template::json_error_msg;
pub use template::override_template;
pub(in crate::onboarding) use template::summon_policy;

// ── overrides ───────────────────────────────────────────────────────────────

const ONBOARDING_OVERRIDE_KEYS: &[&str] = &[
    "repo",
    "summon",
    "workspaces",
    "primary_workspace",
    "commands",
    "areas",
    "entrypoints",
    "caution_zones",
    "generated_paths",
    "dangerous_paths",
    "navigation_recipes",
    "notes",
];

const ONBOARDING_REPO_OVERRIDE_KEYS: &[&str] = &[
    "knowledge_service_v1",
    "name",
    "root",
    "kind",
    "languages",
    "primary_language",
    "package_manager",
    "manifests",
];

const ONBOARDING_SUMMON_OVERRIDE_KEYS: &[&str] = &["description", "recommended_when", "skip_when"];

pub(in crate::onboarding) fn unknown_override_errors(entries: &[(String, Value)]) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, value) in entries {
        if !ONBOARDING_OVERRIDE_KEYS.contains(&key.as_str()) {
            errors.push(format!(
                "unknown field $.{key}; allowed keys: {}",
                ONBOARDING_OVERRIDE_KEYS.join(", ")
            ));
            continue;
        }
        let nested_allowed = match key.as_str() {
            "repo" => Some(ONBOARDING_REPO_OVERRIDE_KEYS),
            "summon" => Some(ONBOARDING_SUMMON_OVERRIDE_KEYS),
            _ => None,
        };
        if let (Some(allowed), Some(nested)) = (nested_allowed, value.as_object()) {
            for (nested_key, _) in nested {
                if !allowed.contains(&nested_key.as_str()) {
                    errors.push(format!(
                        "unknown field $.{key}.{nested_key}; allowed keys: {}",
                        allowed.join(", ")
                    ));
                }
            }
        }
    }
    errors
}

/// `_load_overrides`: onboarding override payload with the exact Python
/// tolerances — missing → `{}`, unreadable/invalid/non-object →
/// `{_invalid_override: true, _source: …}`, else payload + `_source`.
pub(in crate::onboarding) fn invalid_override() -> Value {
    obj(vec![
        ("_invalid_override", Value::Bool(true)),
        ("_source", Value::str(ONBOARDING_OVERRIDE_PATH)),
    ])
}

/// Validate the contents of one onboarding override document.
pub(in crate::onboarding) fn validate_override_text(text: &str) -> Value {
    let payload = match pyjson::loads(text) {
        Ok(payload) => payload,
        Err(error) => {
            return obj(vec![
                ("ok", Value::Bool(false)),
                ("exists", Value::Bool(true)),
                ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
                (
                    "errors",
                    Value::Array(vec![Value::str(format!(
                        "invalid JSON: {}",
                        json_error_msg(&error)
                    ))]),
                ),
            ]);
        }
    };
    let Some(entries) = payload.as_object() else {
        return obj(vec![
            ("ok", Value::Bool(false)),
            ("exists", Value::Bool(true)),
            ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
            (
                "errors",
                Value::Array(vec![Value::str("override root must be a JSON object")]),
            ),
        ]);
    };
    let mut errors: Vec<Value> = Vec::new();
    errors.extend(unknown_override_errors(entries).into_iter().map(Value::str));
    if let Some(notes) = payload.get("notes") {
        let valid = match notes {
            Value::Null => true,
            Value::Array(items) => items.iter().all(|item| matches!(item, Value::Str(_))),
            _ => false,
        };
        if !valid {
            errors.push(Value::str("notes must be a list of strings"));
        }
    }
    if let Some(commands) = payload.get("commands") {
        if !matches!(commands, Value::Null | Value::Array(_)) {
            errors.push(Value::str("commands must be a list"));
        }
    }
    if let Some(summon) = payload.get("summon") {
        if !matches!(summon, Value::Null | Value::Object(_)) {
            errors.push(Value::str("summon must be an object"));
        }
    }
    obj(vec![
        ("ok", Value::Bool(errors.is_empty())),
        ("exists", Value::Bool(true)),
        ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
        ("errors", Value::Array(errors)),
    ])
}

/// `validate_overrides`: validation status for the onboarding override
/// file — the exact Python result dict shape.
pub fn validate_overrides(repo_path: &Path) -> Value {
    let repo_path = resolve_path(repo_path);
    let override_path = repo_path.join(ONBOARDING_OVERRIDE_PATH);
    if !override_path.exists() {
        return obj(vec![
            ("ok", Value::Bool(true)),
            ("exists", Value::Bool(false)),
            ("path", Value::str(ONBOARDING_OVERRIDE_PATH)),
            ("errors", Value::Array(vec![])),
        ]);
    }
    let text = std::fs::read_to_string(&override_path).unwrap_or_default();
    validate_override_text(&text)
}
