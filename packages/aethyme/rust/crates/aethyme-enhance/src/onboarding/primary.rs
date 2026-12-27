//! The primary command and entrypoint of each kind.

use super::*;

pub(in crate::onboarding) fn primary_commands_map(
    commands: &[Value],
    primary_workspace_root: Option<&str>,
) -> Value {
    let mut primary = Value::object();
    for kind in ["install", "dev", "fast_test", "full_test", "lint", "build"] {
        let mut ranked: Vec<&Value> = commands
            .iter()
            .filter(|c| c.get("kind").map(Value::py_str).as_deref() == Some(kind))
            .filter(|c| {
                primary_workspace_root.is_none()
                    || c.get("workspace_root").is_none()
                    || c.get("workspace_root").and_then(Value::as_str) == primary_workspace_root
            })
            .collect();
        ranked.sort_by(|a, b| {
            let key = |c: &Value| {
                (
                    source_priority(kind, &c.get("source").unwrap_or(&Value::Null).py_str()),
                    if c.get("workspace_root").is_some() {
                        0
                    } else {
                        1
                    },
                    -confidence_rank(&c.get("confidence").unwrap_or(&Value::Null).py_str()),
                    c.get("command").unwrap_or(&Value::Null).py_str(),
                )
            };
            key(a).cmp(&key(b))
        });
        if let Some(first) = ranked.first() {
            primary.set(
                kind,
                Value::str(first.get("command").unwrap_or(&Value::Null).py_str()),
            );
        }
    }
    primary
}

pub(in crate::onboarding) fn primary_entrypoints_map(entrypoints: &[Value]) -> Value {
    let mut primary = Value::object();
    for role in ["app", "cli", "worker", "test"] {
        let mut ranked: Vec<&Value> = entrypoints
            .iter()
            .filter(|e| e.get("role").map(Value::py_str).as_deref() == Some(role))
            .collect();
        ranked.sort_by(|a, b| {
            let key = |e: &Value| {
                (
                    entrypoint_relevance_priority(
                        &e.get("relevance").unwrap_or(&Value::Null).py_str(),
                    ),
                    -confidence_rank(&e.get("confidence").unwrap_or(&Value::Null).py_str()),
                    entrypoint_kind_priority(&e.get("kind").unwrap_or(&Value::Null).py_str()),
                    e.get("path").unwrap_or(&Value::Null).py_str(),
                )
            };
            key(a).cmp(&key(b))
        });
        if let Some(first) = ranked.first() {
            primary.set(role, (*first).clone());
        }
    }
    primary
}

fn source_priority(kind: &str, source: &str) -> i32 {
    if matches!(
        kind,
        "install" | "fast_test" | "full_test" | "lint" | "build"
    ) {
        if source.starts_with("justfile") || source.starts_with("Justfile") {
            return 0;
        }
        if source.starts_with("Makefile") {
            return 1;
        }
    }
    if source.starts_with("package.json") {
        return 2;
    }
    if source == "Cargo.toml" {
        return 3;
    }
    if source == "pyproject.toml" {
        return 4;
    }
    if source == "composer.json" {
        return 5;
    }
    if source.starts_with("Procfile") {
        return 6;
    }
    if source.starts_with("docker-compose") || source.starts_with("compose") {
        return 7;
    }
    if source == "github-actions" {
        return 8;
    }
    99
}

pub(in crate::onboarding) fn first_command_of_kind(
    commands: &Value,
    kind: &str,
) -> Result<Option<Value>, String> {
    let Some(items) = commands.as_array() else {
        return Ok(None);
    };
    for command in items {
        if !command.is_object() {
            return Err("onboarding commands entries must be objects".to_string());
        }
        if command.get("kind").map(Value::py_str).as_deref() == Some(kind) {
            return Ok(Some(Value::str(
                command.get("command").unwrap_or(&Value::Null).py_str(),
            )));
        }
    }
    Ok(None)
}
