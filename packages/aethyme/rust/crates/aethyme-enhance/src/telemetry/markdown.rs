//! Rendering and writing the status artifacts.

use super::*;

/// Render the experience status artifact as compact Markdown.
pub fn render_status_markdown(status: &Value) -> Result<String, String> {
    let enhancement = req(status, "enhancement")?;
    let artifacts = req(status, "artifacts")?;
    let kpis = req(status, "kpis")?;
    let signals = req(status, "signals")?;
    let suggestions = req(status, "suggestions")?;
    let recommendation = req(status, "recommended_next_action")?;

    let truthy_of =
        |value: &Value, key: &str| -> bool { value.get(key).map(Value::truthy).unwrap_or(false) };

    let mut lines: Vec<String> = vec![
        "# Aethyme Experience Status".to_string(),
        String::new(),
        "## Summary".to_string(),
        String::new(),
        format!(
            "- Enhancement installed: `{}`",
            py_yes_no(truthy_of(enhancement, "installed"))
        ),
        format!(
            "- Enhancement verified: `{}`",
            py_yes_no(truthy_of(enhancement, "verified"))
        ),
        format!(
            "- Onboarding present: `{}`",
            py_yes_no(truthy_of(artifacts, "onboarding_present"))
        ),
        format!(
            "- Act starter present: `{}`",
            py_yes_no(truthy_of(artifacts, "act_present"))
        ),
        format!(
            "- Override exists: `{}`",
            py_yes_no(truthy_of(artifacts, "override_exists"))
        ),
        format!(
            "- Override regeneration required: `{}`",
            py_yes_no(truthy_of(artifacts, "override_regeneration_required"))
        ),
        format!(
            "- Wrapper invocations: `{}`",
            kpis.get("wrapper_total").unwrap_or(&Value::Int(0)).py_str()
        ),
        format!(
            "- Fast test detected: `{}`",
            py_yes_no(truthy_of(kpis, "act_has_fast_test"))
        ),
        String::new(),
        "## Attention Signals".to_string(),
        String::new(),
    ];
    if signals.truthy() {
        if let Some(items) = signals.as_array() {
            for signal in items {
                lines.push(format!(
                    "- `{}` `{}`: {}",
                    req(signal, "status")?.py_str(),
                    req(signal, "code")?.py_str(),
                    req(signal, "message")?.py_str(),
                ));
            }
        }
    } else {
        lines.push("- none".to_string());
    }

    lines.push(String::new());
    lines.push("## Suggestions".to_string());
    lines.push(String::new());
    if suggestions.truthy() {
        if let Some(items) = suggestions.as_array() {
            for suggestion in items {
                lines.push(format!(
                    "- `{}`: {}",
                    req(suggestion, "code")?.py_str(),
                    req(suggestion, "message")?.py_str(),
                ));
            }
        }
    } else {
        lines.push("- none".to_string());
    }

    lines.push(String::new());
    lines.push("## Recommended Next Action".to_string());
    lines.push(String::new());
    lines.push(format!(
        "- Command: `{}`",
        req(recommendation, "command")?.py_str()
    ));
    lines.push(format!(
        "- Reason: {}",
        req(recommendation, "reason")?.py_str()
    ));
    if artifacts
        .get("stale_targets")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        let stale = artifacts.get("stale_targets").expect("checked above");
        let joined = stale
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(Value::py_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        lines.push(format!("- Stale targets: `{joined}`"));
    }

    if let Some(recent) = status.get("recent_events") {
        if recent.truthy() {
            lines.push(String::new());
            lines.push("## Recent Events".to_string());
            lines.push(String::new());
            if let Some(items) = recent.as_array() {
                for event in items {
                    lines.push(format!(
                        "- `{}` `{}`",
                        req(event, "timestamp")?.py_str(),
                        req(event, "event_type")?.py_str(),
                    ));
                }
            }
        }
    }

    Ok(format!("{}\n", lines.join("\n")))
}

/// Render the ignored experience-status projections without writing them.
/// Review/apply workflows use these exact bytes in their digest-bound plan.
pub fn render_status_artifacts(repo_path: &Path) -> Result<Vec<RenderedStatusArtifact>, String> {
    let repo_path = resolve_path(repo_path);
    let status = build_status_artifact(&repo_path)?;
    projections::render(&status)
}

/// Write repo-local experience status artifacts; return the status payload.
pub fn write_status_artifacts(repo_path: &Path) -> Result<Value, String> {
    let repo_path = resolve_path(repo_path);
    let status = build_status_artifact(&repo_path)?;
    let status_json_path = repo_path.join(STATUS_JSON_PATH);
    ensure_no_symlink_in_path(&repo_path, &status_json_path)?;
    if let Some(parent) = status_json_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    for artifact in projections::render(&status)? {
        let path = repo_path.join(artifact.path);
        ensure_no_symlink_in_path(&repo_path, &path)?;
        std::fs::write(&path, artifact.bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(status)
}
