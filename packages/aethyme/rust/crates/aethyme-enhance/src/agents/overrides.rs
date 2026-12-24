//! The repository's `agents.json` override file.

use super::*;

const AGENT_OVERRIDE_KEYS: &[&str] = &[
    "repo_summary",
    "hard_constraints",
    "validation_rules",
    "commit_hygiene_notes",
    "summon_policy_notes",
    "maintainer_markdown",
];

/// `_load_agents_overrides`: missing → `{}`, unreadable/invalid/non-object
/// → `{_invalid_override: true, _source: …}`, else payload + `_source`
/// appended — the exact Python tolerances.
pub fn load_agents_overrides(repo: &Path) -> Value {
    let override_path = repo.join(AGENTS_OVERRIDE_PATH);
    if !override_path.exists() {
        return Value::object();
    }
    let invalid = || {
        let mut marker = Value::object();
        marker.set("_invalid_override", Value::Bool(true));
        marker.set("_source", Value::str(AGENTS_OVERRIDE_PATH));
        marker
    };
    let Ok(text) = std::fs::read_to_string(&override_path) else {
        return invalid();
    };
    let Ok(mut payload) = pyjson::loads(&text) else {
        return invalid();
    };
    let Some(entries) = payload.as_object() else {
        return invalid();
    };
    if entries
        .iter()
        .any(|(key, _)| !AGENT_OVERRIDE_KEYS.contains(&key.as_str()))
    {
        return invalid();
    }
    payload.set("_source", Value::str(AGENTS_OVERRIDE_PATH));
    payload
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// `agents_override_template`: starter agents override for repo-specific
/// root instructions.
pub fn agents_override_template() -> Value {
    let str_list =
        |items: &[&str]| -> Value { Value::Array(items.iter().map(|s| Value::str(*s)).collect()) };
    obj(vec![
        (
            "repo_summary",
            Value::str("One-paragraph repo-specific summary for agents."),
        ),
        (
            "hard_constraints",
            str_list(&["Never bypass tenant isolation or authorization checks."]),
        ),
        (
            "validation_rules",
            str_list(&["Run the smallest relevant test set before broader suites."]),
        ),
        (
            "commit_hygiene_notes",
            str_list(&[
                "Document domain invariants in the Memory section for substantive commits.",
            ]),
        ),
        (
            "summon_policy_notes",
            str_list(&["Load repo-onboarding first for broad or unfamiliar tasks."]),
        ),
        (
            "maintainer_markdown",
            Value::str("## Domain Notes\n\nAdd compact repo-specific guidance here."),
        ),
    ])
}

/// `validate_agents_overrides`: validation status for the agents override
/// file — the exact Python result dict shape.
pub fn validate_agents_overrides(repo: &Path) -> Value {
    let repo = crate::util::resolve_path(repo);
    let override_path = repo.join(AGENTS_OVERRIDE_PATH);
    if !override_path.exists() {
        return obj(vec![
            ("ok", Value::Bool(true)),
            ("exists", Value::Bool(false)),
            ("path", Value::str(AGENTS_OVERRIDE_PATH)),
            ("errors", Value::Array(vec![])),
        ]);
    }
    let text = std::fs::read_to_string(&override_path).unwrap_or_default();
    let payload = match pyjson::loads(&text) {
        Ok(payload) => payload,
        Err(error) => {
            return obj(vec![
                ("ok", Value::Bool(false)),
                ("exists", Value::Bool(true)),
                ("path", Value::str(AGENTS_OVERRIDE_PATH)),
                (
                    "errors",
                    Value::Array(vec![Value::str(format!(
                        "invalid JSON: {}",
                        crate::onboarding::json_error_msg(&error)
                    ))]),
                ),
            ]);
        }
    };
    let Some(entries) = payload.as_object() else {
        return obj(vec![
            ("ok", Value::Bool(false)),
            ("exists", Value::Bool(true)),
            ("path", Value::str(AGENTS_OVERRIDE_PATH)),
            (
                "errors",
                Value::Array(vec![Value::str("override root must be a JSON object")]),
            ),
        ]);
    };
    let mut errors: Vec<Value> = Vec::new();
    for (key, _) in entries {
        if !AGENT_OVERRIDE_KEYS.contains(&key.as_str()) {
            errors.push(Value::str(format!(
                "unknown field $.{key}; allowed keys: {}",
                AGENT_OVERRIDE_KEYS.join(", ")
            )));
        }
    }
    // Python: `"repo_summary" in payload and not isinstance(..., str)` —
    // key presence (even null) with a non-string value is an error.
    if let Some(value) = payload.get("repo_summary") {
        if !matches!(value, Value::Str(_)) {
            errors.push(Value::str("repo_summary must be a string"));
        }
    }
    for key in [
        "hard_constraints",
        "validation_rules",
        "commit_hygiene_notes",
        "summon_policy_notes",
    ] {
        if let Some(value) = payload.get(key) {
            let valid = match value {
                Value::Null => true,
                Value::Array(items) => items.iter().all(|item| matches!(item, Value::Str(_))),
                _ => false,
            };
            if !valid {
                errors.push(Value::str(format!("{key} must be a list of strings")));
            }
        }
    }
    if let Some(value) = payload.get("maintainer_markdown") {
        if !matches!(value, Value::Str(_)) {
            errors.push(Value::str("maintainer_markdown must be a string"));
        }
    }
    obj(vec![
        ("ok", Value::Bool(errors.is_empty())),
        ("exists", Value::Bool(true)),
        ("path", Value::str(AGENTS_OVERRIDE_PATH)),
        ("errors", Value::Array(errors)),
    ])
}
