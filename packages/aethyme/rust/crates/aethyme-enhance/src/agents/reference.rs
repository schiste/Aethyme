//! The broker reference document and repository routing.

use super::*;

pub(crate) fn render_broker_reference() -> String {
    include_str!("broker_reference.md").to_string()
}

pub(in crate::agents) fn render_repo_routing(repo: &Path) -> Result<String, String> {
    use crate::onboarding::{
        ACT_CLAUDE_PATH, ACT_CODEX_PATH, ACT_STARTER_JSON_PATH, ONBOARDING_CLAUDE_PATH,
        ONBOARDING_CODEX_PATH, ONBOARDING_JSON_PATH,
    };
    use crate::telemetry::STATUS_MARKDOWN_PATH;

    let onboarding_path = repo.join(ONBOARDING_JSON_PATH);
    let act_path = repo.join(ACT_STARTER_JSON_PATH);
    if !onboarding_path.exists() {
        return Ok(String::new());
    }
    let onboarding_text = std::fs::read_to_string(&onboarding_path)
        .map_err(|e| format!("{}: {e}", onboarding_path.display()))?;
    let onboarding = pyjson::loads(&onboarding_text)
        .map_err(|e| format!("{}: {e}", onboarding_path.display()))?;
    crate::onboarding::validate_onboarding_schema(&onboarding)?;
    let act = if act_path.exists() {
        let act_text = std::fs::read_to_string(&act_path)
            .map_err(|e| format!("{}: {e}", act_path.display()))?;
        pyjson::loads(&act_text).map_err(|e| format!("{}: {e}", act_path.display()))?
    } else {
        Value::object()
    };
    let empty = Value::object();
    let primary_commands = match onboarding.get("primary_commands") {
        Some(v) if v.truthy() => v,
        _ => &empty,
    };
    let primary_entrypoints = match onboarding.get("primary_entrypoints") {
        Some(v) if v.truthy() => v,
        _ => &empty,
    };
    let act_commands = match act.get("commands") {
        Some(v) if v.truthy() => v,
        _ => &empty,
    };
    let fast_test = match primary_commands.get("fast_test") {
        Some(v) if v.truthy() => Some(v.clone()),
        _ => act_commands.get("fast_test").cloned(),
    };
    let app_entrypoint = match primary_entrypoints.get("app") {
        Some(v) if v.truthy() => v.clone(),
        _ => Value::object(),
    };
    let empty_repo = Value::object();
    let repo_facts = match onboarding.get("repo") {
        Some(v) if v.is_object() => v,
        _ => &empty_repo,
    };
    let text = |key: &str| -> Option<String> {
        repo_facts
            .get(key)
            .filter(|value| value.truthy())
            .and_then(Value::as_str)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    // What the repository is, in one line: name, then kind, primary
    // language and package manager when onboarding knows them.
    let mut what = String::new();
    if let Some(name) = text("name") {
        what.push_str(&format!("`{name}`"));
    }
    let shape: Vec<String> = [text("primary_language"), text("kind")]
        .into_iter()
        .flatten()
        .collect();
    if !shape.is_empty() {
        if !what.is_empty() {
            what.push_str(": ");
        }
        what.push_str(&shape.join(" "));
    }
    if let Some(manager) = text("package_manager") {
        what.push_str(&format!(" ({manager})"));
    }
    let mut facts: Vec<String> = Vec::new();
    if !what.trim().is_empty() {
        facts.push(format!("{}.", what.trim()));
    }
    if let Some(fast_test) = fast_test {
        if fast_test.truthy() {
            facts.push(format!("Fast test: `{}`.", fast_test.py_str()));
        }
    }
    if let Some(path) = app_entrypoint.get("path") {
        if path.truthy() {
            facts.push(format!("App entrypoint: `{}`.", path.py_str()));
        }
    }
    let mut lines: Vec<String> = vec!["## This repository".to_string(), String::new()];
    if !facts.is_empty() {
        lines.push(facts.join(" "));
    }
    lines.push(format!(
        "Orientation: `{ONBOARDING_CLAUDE_PATH}`, then `{ACT_CLAUDE_PATH}` (Codex: `{ONBOARDING_CODEX_PATH}`, `{ACT_CODEX_PATH}`). Status: `{STATUS_MARKDOWN_PATH}`."
    ));
    Ok(lines.join("\n"))
}
