//! The sections a repository override adds.

use super::*;

pub(in crate::agents) fn render_agents_override_sections(repo: &Path) -> String {
    let overrides = load_agents_overrides(repo);
    if overrides
        .get("_invalid_override")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        return format!(
            "## Aethyme Override Status\n\nAgents override file `{AGENTS_OVERRIDE_PATH}` is invalid JSON. Fix it and rerun `aethyme deploy --repo \"$PWD\"`.\n"
        );
    }
    let mut sections: Vec<String> = Vec::new();
    if let Some(Value::Str(repo_summary)) = overrides.get("repo_summary") {
        if !repo_summary.trim().is_empty() {
            sections.push(format!("## Repo Summary\n\n{}", repo_summary.trim()));
        }
    }
    sections.extend(render_override_list_section(
        "## Hard Constraints",
        overrides.get("hard_constraints"),
    ));
    sections.extend(render_override_list_section(
        "## Validation Rules",
        overrides.get("validation_rules"),
    ));
    sections.extend(render_override_list_section(
        "## Commit Hygiene Notes",
        overrides.get("commit_hygiene_notes"),
    ));
    sections.extend(render_override_list_section(
        "## Summon Policy Notes",
        overrides.get("summon_policy_notes"),
    ));
    if let Some(Value::Str(maintainer_markdown)) = overrides.get("maintainer_markdown") {
        let trimmed = maintainer_markdown.trim();
        if !trimmed.is_empty() && !looks_like_generated_agents_document(trimmed) {
            sections.push(format!("## Maintainer Notes\n\n{trimmed}"));
        }
    }
    sections.join("\n\n")
}

fn render_override_list_section(title: &str, value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let items: Vec<String> = items
        .iter()
        .filter_map(|item| match item {
            Value::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        })
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    vec![
        title.to_string(),
        items
            .iter()
            .map(|item| format!("- {item}"))
            .collect::<Vec<_>>()
            .join("\n"),
    ]
}
