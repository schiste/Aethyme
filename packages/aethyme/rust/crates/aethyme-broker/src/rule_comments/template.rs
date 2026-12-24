//! Comment keys, markers and template variables.

use super::*;

/// The hidden first line that identifies a rule comment.
pub fn marker(key: &str) -> String {
    format!("{MARKER_PREFIX}{key}{MARKER_SUFFIX}")
}

/// The key of a rule comment, read from its first line.
///
/// Only a comment that *starts* with the marker counts, so a reply quoting
/// one (`> <!-- aethyme:comment:… -->`) is never mistaken for it.
pub fn rule_comment_key(body: &str) -> Option<&str> {
    let first = body.trim_start().lines().next()?;
    let key = first
        .trim_end()
        .strip_prefix(MARKER_PREFIX)?
        .strip_suffix(MARKER_SUFFIX)?;
    valid_key(key).then_some(key)
}

/// A key is a short slug, so it can never close the HTML comment it sits in.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.as_bytes()[0].is_ascii_alphanumeric()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The variables a template names, or why it cannot be rendered.
pub fn template_variables(body: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err("a `{{` is never closed by `}}`".into());
        };
        let name = after[..end].trim();
        if !RULE_COMMENT_VARIABLES.contains(&name) {
            return Err(format!(
                "unknown variable `{{{{{name}}}}}`; a template may use only {}",
                RULE_COMMENT_VARIABLES.join(", ")
            ));
        }
        names.insert(name.to_string());
        rest = &after[end + 2..];
    }
    Ok(names)
}
