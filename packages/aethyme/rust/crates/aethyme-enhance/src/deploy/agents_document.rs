//! The agents document, including migration of hand-owned content.

use super::*;

pub(in crate::deploy) fn ensure_agents_document(
    repo: &Path,
    force: bool,
) -> Result<DeployAction, String> {
    let dest = repo.join("AGENTS.md");
    let content = render_agents_document(Some(repo))?;
    let existed = dest.exists();
    if !existed {
        write_text(repo, &dest, &content)?;
        return Ok(DeployAction {
            relative_path: "AGENTS.md".to_string(),
            action: "created",
        });
    }
    let existing = read_text(&dest)?;
    let content = crate::bridge::preserve_appended_bridge(&existing, &content)?;
    if !force && existing == content {
        return Ok(DeployAction {
            relative_path: "AGENTS.md".to_string(),
            action: "unchanged",
        });
    }
    write_text(repo, &dest, &content)?;
    Ok(DeployAction {
        relative_path: "AGENTS.md".to_string(),
        action: "updated",
    })
}

/// Migrate legacy or hand-edited AGENTS.md content into structured
/// overrides once.
pub(in crate::deploy) fn migrate_legacy_agents_content(
    repo: &Path,
) -> Result<Option<DeployAction>, String> {
    let agents_path = repo.join("AGENTS.md");
    if !agents_path.exists() {
        return Ok(None);
    }
    let existing = read_text(&agents_path)?;
    let legacy_source =
        crate::bridge::strip_appended_bridge(&existing).unwrap_or_else(|| existing.clone());
    let legacy_content = extract_legacy_agents_content(&legacy_source)?;
    if legacy_content.is_empty() {
        return Ok(None);
    }

    let override_path = repo.join(AGENTS_OVERRIDE_PATH);
    let overrides = load_agents_overrides(repo);
    if overrides
        .get("_invalid_override")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let mut clean_overrides = Value::Object(
        overrides
            .as_object()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|(key, _)| !key.starts_with('_'))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
    );
    let existing_markdown = clean_overrides
        .get("maintainer_markdown")
        .and_then(Value::as_str)
        .map(str::to_string);
    match existing_markdown {
        Some(markdown) if !markdown.trim().is_empty() => {
            if markdown.contains(legacy_content.trim()) {
                return Ok(None);
            }
            clean_overrides.set(
                "maintainer_markdown",
                Value::str(format!(
                    "{}\n\n{}",
                    markdown.trim_end(),
                    legacy_content.trim()
                )),
            );
        }
        _ => {
            clean_overrides.set("maintainer_markdown", Value::str(legacy_content.trim()));
        }
    }

    create_parent_dirs(repo, &override_path)?;
    let existed = override_path.exists();
    write_text(
        repo,
        &override_path,
        &format!("{}\n", pyjson::dumps_indent2(&clean_overrides)),
    )?;
    Ok(Some(DeployAction {
        relative_path: AGENTS_OVERRIDE_PATH.to_string(),
        action: if existed { "updated" } else { "created" },
    }))
}

/// Remove old generated Aethyme boilerplate from maintainer overrides.
pub(in crate::deploy) fn drop_stale_generated_agents_override(
    repo: &Path,
) -> Result<Option<DeployAction>, String> {
    let override_path = repo.join(AGENTS_OVERRIDE_PATH);
    if !override_path.exists() {
        return Ok(None);
    }
    let overrides = load_agents_overrides(repo);
    if overrides
        .get("_invalid_override")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let is_stale = overrides
        .get("maintainer_markdown")
        .and_then(Value::as_str)
        .map(|markdown| looks_like_generated_agents_document(markdown.trim()))
        .unwrap_or(false);
    if !is_stale {
        return Ok(None);
    }

    let clean_overrides = Value::Object(
        overrides
            .as_object()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|(key, _)| !key.starts_with('_') && key != "maintainer_markdown")
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
    );
    if clean_overrides.truthy() {
        write_text(
            repo,
            &override_path,
            &format!("{}\n", pyjson::dumps_indent2(&clean_overrides)),
        )?;
    } else {
        std::fs::remove_file(&override_path)
            .map_err(|e| format!("{}: {e}", override_path.display()))?;
    }
    Ok(Some(DeployAction {
        relative_path: AGENTS_OVERRIDE_PATH.to_string(),
        action: "updated",
    }))
}
