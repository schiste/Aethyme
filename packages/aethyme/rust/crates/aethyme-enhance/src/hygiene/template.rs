//! The commit message template of a commit type.

use super::*;

pub(in crate::hygiene) fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The typed commit message template used by Aethyme commit hygiene.
pub fn default_template(commit_type: &str, scope: &str) -> String {
    let policy = commit_policy(commit_type).unwrap_or_else(|| {
        commit_policy("fix").expect("the built-in fix commit policy must exist")
    });
    let mut lines = vec![format!("{}({scope}): short summary", policy.commit_type)];
    if !policy.body_required {
        return format!("{}\n", lines[0]);
    }
    for section in policy.required_sections {
        lines.push(String::new());
        lines.push(format!("{section}:"));
        lines.push(if *section == "Validation" {
            "- ...".to_string()
        } else {
            "...".to_string()
        });
    }
    lines.extend(
        [
            "",
            "Alternatives considered:",
            "- ...",
            "",
            "Risks:",
            "- ...",
            "",
            "Memory:",
            "...",
        ]
        .map(str::to_string),
    );
    format!("{}\n", lines.join("\n"))
}
