//! Rendering one rule comment.

use super::*;

/// Render a value as inert text inside a comment.
///
/// Markdown control characters are escaped, line breaks become spaces, and
/// `@` gets a zero-width joiner so a path or reason can never mention anyone.
pub fn escape_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '#' | '+' | '-' | '!' | '|' | '<'
            | '>' | '~' | '{' | '}' => {
                out.push('\\');
                out.push(ch);
            }
            '@' => out.push_str("@\u{200d}"),
            '\n' | '\r' | '\t' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn variable_value(
    name: &str,
    change: &ChangeClassification,
    rule: &str,
    context: &RuleCommentContext,
) -> String {
    match name {
        "tier" => change.tier.as_str().to_string(),
        "risk" => change.risk.clone(),
        "files_changed" => change.size.files_changed.to_string(),
        "lines_added" => change.size.lines_added.to_string(),
        "lines_deleted" => change.size.lines_deleted.to_string(),
        "churn" => change.size.churn.to_string(),
        "signals" => {
            let set = change.signals.set_names();
            if set.is_empty() {
                "none".to_string()
            } else {
                set.join(", ")
            }
        }
        "reasons" => change.reasons.join("; "),
        "rule" => rule.to_string(),
        "pr_number" => context.pull_request.to_string(),
        "head" => context.head.clone(),
        "head_short" => context.head.chars().take(12).collect(),
        "base" => context.base.clone(),
        _ => String::new(),
    }
}

/// The comment body for one rule: marker line, then the rendered template.
///
/// Variables were checked at load; one that is somehow unknown renders empty
/// rather than leaving template syntax on the pull request.
pub fn render_rule_comment(
    key: &str,
    template: &str,
    change: &ChangeClassification,
    rule: &str,
    context: &RuleCommentContext,
) -> String {
    let mut out = String::new();
    out.push_str(&marker(key));
    out.push('\n');
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        out.push_str(&escape_value(&variable_value(name, change, rule, context)));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}
