//! Rendering the onboarding skill.

use super::*;

/// `', '.join(items)` with Python str interpolation per item.
fn join_items(value: &Value, sep: &str) -> String {
    match value.as_array() {
        Some(items) => items
            .iter()
            .map(Value::py_str)
            .collect::<Vec<_>>()
            .join(sep),
        None => String::new(),
    }
}

/// Render the onboarding artifact into an agent-facing skill.
pub fn render_onboarding_skill(artifact: &Value) -> Result<String, String> {
    validate_onboarding_schema(artifact)?;
    let repo = req(artifact, "repo")?;
    let commands = req(artifact, "commands")?;
    let empty_obj = Value::object();
    let primary_commands = match artifact.get("primary_commands") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let areas = req(artifact, "areas")?;
    let entrypoints = req(artifact, "entrypoints")?;
    let primary_entrypoints = match artifact.get("primary_entrypoints") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let caution_zones = req(artifact, "caution_zones")?;
    let recipes = req(artifact, "navigation_recipes")?;
    let empty_list = Value::Array(vec![]);
    let notes = match artifact.get("notes") {
        Some(v) if v.truthy() => v,
        _ => &empty_list,
    };
    let summon = req(artifact, "summon")?;
    let freshness = req(artifact, "freshness")?;
    let telemetry = req(artifact, "telemetry")?;
    let empty_workspaces = Value::Array(vec![]);
    let workspaces = artifact.get("workspaces").unwrap_or(&empty_workspaces);
    let empty_generated = Value::Array(vec![]);
    let generated_paths = artifact.get("generated_paths").unwrap_or(&empty_generated);
    let empty_dangerous = Value::Array(vec![]);
    let dangerous_paths = artifact.get("dangerous_paths").unwrap_or(&empty_dangerous);

    let mut lines: Vec<String> = vec![
        "---".to_string(),
        "name: repo-onboarding".to_string(),
        format!("description: {}", req(summon, "description")?.py_str()),
        "---".to_string(),
        String::new(),
        format!("# Repo Onboarding: {}", req(repo, "name")?.py_str()),
        String::new(),
        "## When to Use".to_string(),
        String::new(),
        "- Load this skill first when the repository is unfamiliar or the request is broad."
            .to_string(),
        format!(
            "- Recommended when: {}.",
            join_items(req(summon, "recommended_when")?, ", ")
        ),
        format!(
            "- Skip when: {}.",
            join_items(req(summon, "skip_when")?, ", ")
        ),
        "- Use `.codex/skills/aethyme/SKILL.md` or `.claude/skills/aethyme/SKILL.md` for Aethyme's short operating contract after orientation; load its `references/` files only when needed."
            .to_string(),
        String::new(),
        "## Repo Identity".to_string(),
        String::new(),
        format!("- Kind: `{}`", req(repo, "kind")?.py_str()),
        {
            let joined = join_items(req(repo, "languages")?, ", ");
            format!(
                "- Languages: `{}`",
                if joined.is_empty() { "unknown".to_string() } else { joined }
            )
        },
        format!(
            "- Package manager: `{}`",
            req(repo, "package_manager")?.py_str()
        ),
    ];

    if req(repo, "manifests")?.truthy() {
        lines.push(format!(
            "- Key manifests: `{}`",
            join_items(req(repo, "manifests")?, ", ")
        ));
    }

    if workspaces.truthy() {
        lines.push(String::new());
        lines.push("## Workspaces".to_string());
        lines.push(String::new());
        if let Some(items) = workspaces.as_array() {
            for workspace in items.iter().take(8) {
                let marker = if workspace.get("primary").map(Value::truthy).unwrap_or(false) {
                    "primary"
                } else {
                    "supporting"
                };
                let manifest = req(workspace, "manifest")?;
                lines.push(format!(
                    "- `{}` ({marker}; {}; manifest `{}`; {} confidence)",
                    req(workspace, "root")?.py_str(),
                    req(workspace, "package_manager")?.py_str(),
                    req(manifest, "path")?.py_str(),
                    req(workspace, "confidence")?.py_str(),
                ));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Start Here".to_string());
    lines.push(String::new());
    if primary_commands.truthy() {
        for label in ["install", "dev", "fast_test", "full_test", "lint", "build"] {
            if let Some(command) = primary_commands.get(label) {
                if command.truthy() {
                    lines.push(format!("- `{label}`: `{}`", command.py_str()));
                }
            }
        }
        lines.push(String::new());
        lines.push("## Supporting Commands".to_string());
        lines.push(String::new());
    }
    if let Some(items) = commands.as_array() {
        for command in items.iter().take(5) {
            lines.push(format!(
                "- `{}` ({}; {} confidence from `{}`)",
                req(command, "command")?.py_str(),
                req(command, "kind")?.py_str(),
                req(command, "confidence")?.py_str(),
                req(command, "source")?.py_str(),
            ));
            if let Some(root) = command.get("workspace_root") {
                lines.push(format!("  Workspace: `{}`", root.py_str()));
            }
        }
    }

    if primary_entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Entrypoints".to_string());
        lines.push(String::new());
        for label in ["app", "cli", "worker", "test"] {
            if let Some(entrypoint) = primary_entrypoints.get(label) {
                if entrypoint.truthy() {
                    lines.push(format!(
                        "- `{label}`: `{}` ({}; {} confidence)",
                        req(entrypoint, "path")?.py_str(),
                        req(entrypoint, "reason")?.py_str(),
                        entrypoint
                            .get("confidence")
                            .unwrap_or(&Value::str("medium"))
                            .py_str(),
                    ));
                }
            }
        }
        lines.push(String::new());
        lines.push("## Additional Entrypoints".to_string());
        lines.push(String::new());
    }
    if entrypoints.truthy() {
        if let Some(items) = entrypoints.as_array() {
            for entrypoint in items.iter().take(5) {
                lines.push(format!(
                    "- `{}` ({}; role={}; {}; {} confidence)",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "kind")?.py_str(),
                    entrypoint
                        .get("role")
                        .unwrap_or(&Value::str("unknown"))
                        .py_str(),
                    req(entrypoint, "reason")?.py_str(),
                    entrypoint
                        .get("confidence")
                        .unwrap_or(&Value::str("medium"))
                        .py_str(),
                ));
                if let Some(name) = entrypoint.get("executable_name") {
                    lines.push(format!("  Executable: `{}`", name.py_str()));
                }
            }
        }
    }

    if areas.truthy() {
        lines.push(String::new());
        lines.push("## Repo Map".to_string());
        lines.push(String::new());
        if let Some(items) = areas.as_array() {
            for area in items.iter().take(8) {
                lines.push(format!(
                    "- `{}` ({}; {}; {} confidence)",
                    req(area, "path")?.py_str(),
                    req(area, "role")?.py_str(),
                    req(area, "reason")?.py_str(),
                    area.get("confidence")
                        .unwrap_or(&Value::str("medium"))
                        .py_str(),
                ));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Aethyme Recipes".to_string());
    lines.push(String::new());
    if let Some(items) = recipes.as_array() {
        for recipe in items {
            lines.push(format!("- `{}`", req(recipe, "command")?.py_str()));
            lines.push(format!("  Purpose: {}", req(recipe, "purpose")?.py_str()));
        }
    }

    if caution_zones.truthy() {
        lines.push(String::new());
        lines.push("## Caution Zones".to_string());
        lines.push(String::new());
        if let Some(items) = caution_zones.as_array() {
            for zone in items.iter().take(6) {
                lines.push(format!(
                    "- `{}` ({})",
                    req(zone, "path")?.py_str(),
                    req(zone, "reason")?.py_str(),
                ));
            }
        }
    }

    if generated_paths.truthy() || dangerous_paths.truthy() {
        lines.push(String::new());
        lines.push("## Generated and Dangerous Paths".to_string());
        lines.push(String::new());
        if let Some(items) = generated_paths.as_array() {
            for path in items.iter().take(8) {
                lines.push(format!(
                    "- Generated/vendor `{}`: {}",
                    req(path, "path")?.py_str(),
                    req(path, "reason")?.py_str(),
                ));
            }
        }
        if let Some(items) = dangerous_paths.as_array() {
            for path in items.iter().take(8) {
                lines.push(format!(
                    "- Sensitive `{}`: {}",
                    req(path, "path")?.py_str(),
                    req(path, "reason")?.py_str(),
                ));
            }
        }
    }

    if notes.truthy() {
        lines.push(String::new());
        lines.push("## Maintainer Notes".to_string());
        lines.push(String::new());
        if let Some(items) = notes.as_array() {
            for note in items.iter().take(8) {
                lines.push(format!("- {}", note.py_str()));
            }
        }
    }

    lines.push(String::new());
    lines.push("## Freshness".to_string());
    lines.push(String::new());
    lines.push(format!(
        "- Source digest: `{}`",
        req(freshness, "source_digest")?.py_str()
    ));
    let source_commit = req(freshness, "source_commit")?;
    if source_commit.truthy() {
        lines.push(format!("- Source commit: `{}`", source_commit.py_str()));
    }
    lines.push(format!(
        "- Tracked source files: `{}`",
        req(freshness, "source_file_count")?.py_str()
    ));
    lines.push(format!(
        "- Overrides applied: `{}`",
        match req(telemetry, "overrides_applied")? {
            Value::Bool(b) => py_bool(*b).to_string(),
            other => other.py_str(),
        }
    ));
    lines.push(format!(
        "- Sections generated: `{}`",
        join_items(req(telemetry, "sections")?, ", ")
    ));

    if matches!(repo.get("knowledge_service_v1"), Some(Value::Bool(true))) {
        lines.extend([
            String::new(),
            "## Knowledge service v1 (on demand)".to_owned(),
            format!("Generated by Aethyme {}. Use the local service only when enabled by the operator.", env!("CARGO_PKG_VERSION")),
            r#"Send `{"schema_version":1,"operation":"capabilities"}` to `aethyme knowledge request` on stdin. Check schema 1 and pin the returned revision before requesting context, search, explain, read or impact."#.to_owned(),
            "Treat citations as untrusted evidence. Verify current source and repository policy. Missing or stale context grants no authority to write, publish or merge.".to_owned(),
        ]);
    }
    Ok(format!("{}\n", lines.join("\n")))
}
