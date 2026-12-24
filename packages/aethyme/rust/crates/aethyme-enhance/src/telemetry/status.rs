//! The status artifact and its KPIs.

use super::*;

/// Build a compact repo experience status artifact.
pub fn build_status_artifact(repo_path: &Path) -> Result<Value, String> {
    let report = detailed_report(repo_path)?;
    let recommendation = recommended_next_action(&report);
    let empty_obj = Value::object();
    let empty_list = Value::Array(vec![]);
    let by_type = report.get("by_type").unwrap_or(&empty_obj);
    let latest_payloads = report.get("latest_payloads").unwrap_or(&empty_obj);
    let freshness = report.get("freshness").unwrap_or(&empty_obj);
    let kpis = report.get("kpis").unwrap_or(&empty_obj);
    let count_of = |key: &str| -> i128 {
        match by_type.get(key) {
            Some(Value::Int(n)) => *n,
            _ => 0,
        }
    };
    let recent_events = report.get("recent_events").unwrap_or(&empty_list);
    let recent_tail: Value = match recent_events.as_array() {
        Some(items) => Value::Array(items.iter().rev().take(5).rev().cloned().collect()),
        None => Value::Array(vec![]),
    };
    Ok(obj(vec![
        ("schema_version", Value::str("aethyme-experience-status-v1")),
        (
            "path",
            obj(vec![
                (
                    "telemetry",
                    report.get("path").cloned().unwrap_or(Value::Null),
                ),
                ("status_json", Value::str(STATUS_JSON_PATH)),
                ("status_markdown", Value::str(STATUS_MARKDOWN_PATH)),
            ]),
        ),
        (
            "enhancement",
            obj(vec![
                ("installed", Value::Bool(count_of("enhance.deploy") > 0)),
                ("verified", Value::Bool(count_of("enhance.verify") > 0)),
            ]),
        ),
        (
            "artifacts",
            obj(vec![
                (
                    "onboarding_present",
                    Value::Bool(latest_onboarding_payload(latest_payloads).truthy()),
                ),
                (
                    "act_present",
                    Value::Bool(latest_act_payload(latest_payloads).truthy()),
                ),
                (
                    "override_exists",
                    Value::Bool(
                        freshness
                            .get("override_exists")
                            .map(Value::truthy)
                            .unwrap_or(false),
                    ),
                ),
                (
                    "override_regeneration_required",
                    Value::Bool(
                        freshness
                            .get("regeneration_required")
                            .map(Value::truthy)
                            .unwrap_or(false),
                    ),
                ),
                (
                    "stale_targets",
                    match freshness.get("stale_targets") {
                        Some(v) if v.truthy() => v.clone(),
                        _ => Value::Array(vec![]),
                    },
                ),
            ]),
        ),
        ("kpis", kpis.clone()),
        (
            "signals",
            match kpis.get("signals") {
                Some(v) => v.clone(),
                None => Value::Array(vec![]),
            },
        ),
        (
            "suggestions",
            match kpis.get("suggestions") {
                Some(v) => v.clone(),
                None => Value::Array(vec![]),
            },
        ),
        (
            "wrapper_invocations",
            report
                .get("wrapper_invocations")
                .cloned()
                .unwrap_or(Value::object()),
        ),
        ("recent_events", recent_tail),
        ("recommended_next_action", recommendation),
    ]))
}

pub(in crate::telemetry) fn derive_kpis(
    latest_payloads: &Value,
    wrapper_invocations: &Value,
    counts: &Value,
    freshness: &Value,
) -> Value {
    let onboarding = latest_onboarding_payload(latest_payloads);
    let act = latest_act_payload(latest_payloads);
    let wrapper_total: i128 = wrapper_invocations
        .as_object()
        .map(|entries| {
            entries
                .iter()
                .map(|(_, v)| match v {
                    Value::Int(n) => *n,
                    _ => 0,
                })
                .sum()
        })
        .unwrap_or(0);

    let deploy_count = match counts.get("enhance.deploy") {
        Some(Value::Int(n)) => *n,
        _ => 0,
    };

    let mut signals: Vec<Value> = Vec::new();
    if deploy_count > 0 && wrapper_total == 0 {
        signals.push(obj(vec![
            ("status", Value::str("attention")),
            ("code", Value::str("enhanced_but_no_wrapper_usage")),
            (
                "message",
                Value::str(
                    "Enhancement was deployed, but no Aethyme wrapper invocation has been recorded yet.",
                ),
            ),
        ]));
    }
    if onboarding
        .get("override_invalid")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        signals.push(obj(vec![
            ("status", Value::str("attention")),
            ("code", Value::str("invalid_override_present")),
            (
                "message",
                Value::str("Onboarding override file exists but is invalid."),
            ),
        ]));
    }
    let act_has_fast_test = act.get("has_fast_test").map(Value::truthy).unwrap_or(false);
    if onboarding.truthy() && !act_has_fast_test {
        signals.push(obj(vec![
            ("status", Value::str("attention")),
            ("code", Value::str("no_fast_test_detected")),
            (
                "message",
                Value::str("Onboarding/Act artifacts exist but no fast test command was detected."),
            ),
        ]));
    }
    if onboarding
        .get("overrides_applied")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        signals.push(obj(vec![
            ("status", Value::str("info")),
            ("code", Value::str("maintainer_overrides_active")),
            (
                "message",
                Value::str("Maintainer onboarding overrides are active for this repository."),
            ),
        ]));
    }
    if freshness
        .get("regeneration_required")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        let stale_joined = freshness
            .get("stale_targets")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(Value::py_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        signals.push(obj(vec![
            ("status", Value::str("attention")),
            ("code", Value::str("override_regeneration_required")),
            (
                "message",
                Value::str(format!(
                    "Onboarding overrides changed after generated artifacts and require regeneration ({stale_joined})."
                )),
            ),
        ]));
    }

    let suggestions = suggestions_from_signals(&signals);
    obj(vec![
        ("wrapper_total", Value::Int(wrapper_total)),
        (
            "onboarding_commands",
            onboarding.get("commands").cloned().unwrap_or(Value::Int(0)),
        ),
        (
            "onboarding_notes",
            onboarding.get("notes").cloned().unwrap_or(Value::Int(0)),
        ),
        (
            "act_has_fast_test",
            act.get("has_fast_test")
                .cloned()
                .unwrap_or(Value::Bool(false)),
        ),
        (
            "override_regeneration_required",
            Value::Bool(
                freshness
                    .get("regeneration_required")
                    .map(Value::truthy)
                    .unwrap_or(false),
            ),
        ),
        (
            "stale_targets",
            freshness
                .get("stale_targets")
                .cloned()
                .unwrap_or(Value::Array(vec![])),
        ),
        ("signals", Value::Array(signals)),
        ("suggestions", Value::Array(suggestions)),
    ])
}
