//! Rendering the act skill.

use super::*;

/// Render the Act starter artifact into an agent-facing skill.
pub fn render_act_skill(artifact: &Value) -> Result<String, String> {
    let repo = req(artifact, "repo")?;
    let commands = req(artifact, "commands")?;
    let entrypoints = req(artifact, "entrypoints")?;
    let empty_obj = Value::object();
    let primary_entrypoints = match artifact.get("primary_entrypoints") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let caution_zones = req(artifact, "caution_zones")?;
    let checklists = req(artifact, "starter_checklists")?;

    let mut lines: Vec<String> = vec![
        "---".to_string(),
        "name: repo-act".to_string(),
        "description: Use after repo-onboarding or Explore when moving from orientation into execution planning, debugging checklists, and validation steps. Skip when only broad repo orientation is needed."
            .to_string(),
        "---".to_string(),
        String::new(),
        format!("# Repo Act: {}", req(repo, "name")?.py_str()),
        String::new(),
        "## When to Use".to_string(),
        String::new(),
        "- Load this after repo-onboarding when the next step is execution or validation planning."
            .to_string(),
        "- Skip it for broad repo overview questions with no action plan yet.".to_string(),
        String::new(),
        "## Debugging Checklist".to_string(),
        String::new(),
    ];
    if let Some(items) = req(checklists, "debugging")?.as_array() {
        for item in items {
            lines.push(format!("- {}", item.py_str()));
        }
    }
    lines.push(String::new());
    lines.push("## Validation Checklist".to_string());
    lines.push(String::new());
    if let Some(items) = req(checklists, "change_validation")?.as_array() {
        for item in items {
            lines.push(format!("- {}", item.py_str()));
        }
    }
    lines.push(String::new());
    lines.push("## Useful Commands".to_string());
    lines.push(String::new());
    if let Some(entries) = commands.as_object() {
        for (label, command) in entries {
            if command.truthy() {
                lines.push(format!("- `{label}`: `{}`", command.py_str()));
            }
        }
    }
    if primary_entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Primary Entrypoints".to_string());
        lines.push(String::new());
        if let Some(entries) = primary_entrypoints.as_object() {
            for (label, entrypoint) in entries {
                lines.push(format!(
                    "- `{label}`: `{}` ({})",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "reason")?.py_str(),
                ));
            }
        }
    }
    if entrypoints.truthy() {
        lines.push(String::new());
        lines.push("## Likely Entrypoints".to_string());
        lines.push(String::new());
        if let Some(items) = entrypoints.as_array() {
            for entrypoint in items {
                lines.push(format!(
                    "- `{}` ({})",
                    req(entrypoint, "path")?.py_str(),
                    req(entrypoint, "reason")?.py_str(),
                ));
            }
        }
    }
    if caution_zones.truthy() {
        lines.push(String::new());
        lines.push("## Caution Zones".to_string());
        lines.push(String::new());
        if let Some(items) = caution_zones.as_array() {
            for zone in items {
                lines.push(format!(
                    "- `{}` ({})",
                    req(zone, "path")?.py_str(),
                    req(zone, "reason")?.py_str(),
                ));
            }
        }
    }
    Ok(format!("{}\n", lines.join("\n")))
}
