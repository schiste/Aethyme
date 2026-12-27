//! Suggestions drawn from the recorded signals.

use super::*;

pub(in crate::telemetry) fn suggestions_from_signals(signals: &[Value]) -> Vec<Value> {
    let codes: Vec<String> = signals
        .iter()
        .filter_map(|signal| signal.get("code").map(Value::py_str))
        .collect();
    let has = |code: &str| codes.iter().any(|c| c == code);
    let mut suggestions = Vec::new();
    if has("enhanced_but_no_wrapper_usage") {
        suggestions.push(obj(vec![
            ("code", Value::str("load_onboarding_and_use_wrapper")),
            (
                "message",
                Value::str(
                    "Load `repo-onboarding` first and invoke `.codex/skills/aethyme/aethyme-explore` or the equivalent Aethyme wrapper for the next broad task.",
                ),
            ),
        ]));
    }
    if has("invalid_override_present") {
        suggestions.push(obj(vec![
            ("code", Value::str("fix_or_reinitialize_override")),
            (
                "message",
                Value::str(
                    "Run `aethyme repo validate-onboarding-overrides <repo>` to inspect errors, then fix the JSON or rerun `aethyme repo init-onboarding-overrides <repo> --force`.",
                ),
            ),
        ]));
    }
    if has("no_fast_test_detected") {
        suggestions.push(obj(vec![
            ("code", Value::str("add_fast_test_override")),
            (
                "message",
                Value::str(
                    "Add a maintainer override for `commands[].test` in `.aethyme/overrides/onboarding.json`, then rerun `aethyme repo compile-skills <repo>` or `aethyme deploy --repo <repo>`.",
                ),
            ),
        ]));
    }
    if has("maintainer_overrides_active") {
        suggestions.push(obj(vec![
            ("code", Value::str("review_override_drift")),
            (
                "message",
                Value::str(
                    "Review whether the override notes and commands are still current after recent repo changes and regenerate onboarding if needed.",
                ),
            ),
        ]));
    }
    if has("override_regeneration_required") {
        suggestions.push(obj(vec![
            ("code", Value::str("regenerate_onboarding_artifacts")),
            (
                "message",
                Value::str(
                    "Rerun `aethyme repo compile-skills <repo>` or `aethyme deploy --repo <repo>` so onboarding and Act artifacts match the current override file.",
                ),
            ),
        ]));
    }
    suggestions
}

pub(in crate::telemetry) fn recommended_next_action(report: &Value) -> Value {
    let empty_obj = Value::object();
    let kpis = match report.get("kpis") {
        Some(v) if v.truthy() => v,
        _ => &empty_obj,
    };
    let suggestion_codes: Vec<String> = kpis
        .get("suggestions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|s| s.get("code").map(Value::py_str))
                .collect()
        })
        .unwrap_or_default();
    let has = |code: &str| suggestion_codes.iter().any(|c| c == code);
    if has("regenerate_onboarding_artifacts") {
        return obj(vec![
            ("command", Value::str("aethyme deploy --repo <repo>")),
            (
                "reason",
                Value::str("Override file is newer than generated onboarding/Act artifacts."),
            ),
        ]);
    }
    if has("fix_or_reinitialize_override") {
        return obj(vec![
            (
                "command",
                Value::str("aethyme repo validate-onboarding-overrides <repo>"),
            ),
            (
                "reason",
                Value::str(
                    "Override file is invalid and should be fixed before relying on generated skills.",
                ),
            ),
        ]);
    }
    if has("load_onboarding_and_use_wrapper") {
        return obj(vec![
            (
                "command",
                Value::str("aethyme repo experience-telemetry <repo>"),
            ),
            (
                "reason",
                Value::str("Enhancement is installed but there is no wrapper usage recorded yet."),
            ),
        ]);
    }
    if has("add_fast_test_override") {
        return obj(vec![
            (
                "command",
                Value::str("aethyme repo init-onboarding-overrides <repo>"),
            ),
            (
                "reason",
                Value::str(
                    "Generated Act starter has no fast test command and may need a maintainer override.",
                ),
            ),
        ]);
    }
    obj(vec![
        (
            "command",
            Value::str("aethyme explore --repo <repo> --request \"<task>\" --format answer-json"),
        ),
        (
            "reason",
            Value::str("Experience layer is in a healthy state; proceed with Explore."),
        ),
    ])
}
