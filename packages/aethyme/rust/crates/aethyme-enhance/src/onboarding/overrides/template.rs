//! The override template, JSON errors and summon policy.

use super::*;

/// `override_template`: the starter onboarding override for maintainers.
pub fn override_template() -> Value {
    obj(vec![
        ("repo", obj(vec![("kind", Value::str("service"))])),
        (
            "commands",
            Value::Array(vec![obj(vec![
                ("kind", Value::str("test")),
                ("command", Value::str("./scripts/test-fast.sh")),
                ("source", Value::str("manual-override")),
                ("confidence", Value::str("high")),
            ])]),
        ),
        (
            "notes",
            str_list(&[
                "Use sandbox credentials from 1Password.",
                "Do not edit generated files under src/gen directly.",
            ]),
        ),
        (
            "summon",
            obj(vec![
                ("recommended_when", str_list(&["first touch", "broad task"])),
                ("skip_when", str_list(&["single known file"])),
            ]),
        ),
    ])
}

/// Python `json.JSONDecodeError.msg` analogue: the pyjson error without
/// its `: char N` position suffix (Python's `.msg` excludes position).
pub fn json_error_msg(error: &str) -> String {
    match error.rfind(": char ") {
        Some(pos) if error[pos + 7..].chars().all(|c| c.is_ascii_digit()) => {
            error[..pos].to_string()
        }
        _ => error.to_string(),
    }
}

pub(in crate::onboarding) fn summon_policy() -> Value {
    obj(vec![
        (
            "description",
            Value::str(
                "Use when starting work in an unfamiliar repository, when the task asks \
for repo overview, setup, architecture, entrypoints, test commands, \
or where to begin. Skip for narrow file-scoped edits once the relevant \
paths are already known.",
            ),
        ),
        (
            "recommended_when",
            str_list(&[
                "first task in repo",
                "repo overview",
                "setup or run instructions",
                "architecture or entrypoints",
                "where should I start",
                "broad debugging or feature-localization request",
            ]),
        ),
        (
            "skip_when",
            str_list(&[
                "known file-scoped edit",
                "follow-up inside already identified area",
                "task already localized to concrete files",
            ]),
        ),
        (
            "task_signals",
            str_list(&[
                "unfamiliar repository",
                "broad task with no path named",
                "user asks how the repo is organized",
            ]),
        ),
    ])
}
