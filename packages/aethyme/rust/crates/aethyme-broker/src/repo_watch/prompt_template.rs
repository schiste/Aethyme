//! Loading and checking the review prompt template.

use super::*;

/// Read `[watch.prompts.review] body` from `.aethyme/config.toml`, if valid.
pub fn load_review_prompt_template(root: &std::path::Path) -> Option<String> {
    let (_, text) =
        aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")
            .ok()??;
    let value: toml::Value = text.parse().ok()?;
    let body = value
        .get("watch")?
        .get("prompts")?
        .get("review")?
        .get("body")?
        .as_str()?
        .to_string();
    review_prompt_variables(&body).ok()?;
    Some(body)
}

/// The variables a review prompt template names, or why it is invalid.
pub fn review_prompt_variables(body: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err("a `{{` is never closed by `}}`".into());
        };
        let name = after[..end].trim();
        if !REVIEW_PROMPT_VARIABLES.contains(&name) {
            return Err(format!(
                "unknown variable `{name}`; a review prompt may use only {}",
                REVIEW_PROMPT_VARIABLES.join(", ")
            ));
        }
        names.insert(name.to_string());
        rest = &after[end + 2..];
    }
    Ok(names)
}
