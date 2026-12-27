//! `experience-telemetry`.

use super::*;

fn experience_report_has_attention(report: &Value) -> bool {
    report
        .get("kpis")
        .and_then(|kpis| kpis.get("signals"))
        .and_then(Value::as_array)
        .map(|signals| {
            signals
                .iter()
                .any(|signal| signal.get("status").and_then(Value::as_str) == Some("attention"))
        })
        .unwrap_or(false)
}

/// `sorted(dict.items())` over an ordered pyjson object (key sort;
/// UTF-8 byte order equals code-point order).
fn sorted_entries(value: &Value) -> Vec<(&String, &Value)> {
    let mut entries: Vec<(&String, &Value)> = value
        .as_object()
        .map(|entries| entries.iter().map(|(k, v)| (k, v)).collect())
        .unwrap_or_default();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
}

pub(in crate::repo_cli) fn join_str_list(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(Value::py_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

pub(in crate::repo_cli) fn run_experience_telemetry(rest: &[String]) -> u8 {
    let parsed = match parse_args(rest, &["--json-output", "--check"], &[]) {
        Ok(parsed) => parsed,
        Err(message) => return usage_error(&message),
    };
    let repo = match require_repo_dir(&parsed) {
        Ok(repo) => repo,
        Err(message) => return usage_error(&message),
    };
    let check_signals = parsed.has_flag("--check");
    let report = match telemetry::detailed_report(&repo) {
        Ok(report) => report,
        Err(message) => return runtime_error(&message),
    };
    if parsed.has_flag("--json-output") {
        println!("{}", pyjson::dumps_indent2(&report));
        if check_signals && experience_report_has_attention(&report) {
            return 1;
        }
        return 0;
    }

    let field = |key: &str| report.get(key).cloned().unwrap_or(Value::Null);
    println!("Path: {}", field("path").py_str());
    println!(
        "Exists: {}",
        if field("exists").truthy() {
            "yes"
        } else {
            "no"
        }
    );
    println!("Events: {}", field("event_count").py_str());
    println!("Last event: {}", {
        let last = field("last_event_type");
        if last.truthy() {
            last.py_str()
        } else {
            "none".to_string()
        }
    });
    let by_type = field("by_type");
    if by_type.truthy() {
        println!("By type:");
        for (event_type, count) in sorted_entries(&by_type) {
            println!("- {event_type}: {}", count.py_str());
        }
    }
    let wrapper_invocations = field("wrapper_invocations");
    if wrapper_invocations.truthy() {
        println!("Wrapper invocations:");
        for (wrapper_name, count) in sorted_entries(&wrapper_invocations) {
            println!("- {wrapper_name}: {}", count.py_str());
        }
    }
    let empty = Value::object();
    let freshness = match report.get("freshness") {
        Some(v) if v.truthy() => v.clone(),
        _ => empty,
    };
    if report.get("kpis").map(Value::truthy).unwrap_or(false) {
        let kpis = report.get("kpis").expect("checked above");
        let kpi = |key: &str| kpis.get(key).cloned().unwrap_or(Value::Null);
        println!("KPIs:");
        println!("- wrapper_total: {}", kpi("wrapper_total").py_str());
        println!(
            "- onboarding_commands: {}",
            kpi("onboarding_commands").py_str()
        );
        println!("- onboarding_notes: {}", kpi("onboarding_notes").py_str());
        println!("- act_has_fast_test: {}", kpi("act_has_fast_test").py_str());
        println!(
            "- override_regeneration_required: {}",
            kpi("override_regeneration_required").py_str()
        );
        if freshness
            .get("override_exists")
            .map(Value::truthy)
            .unwrap_or(false)
        {
            let joined = join_str_list(kpis.get("stale_targets"));
            println!(
                "- stale_targets: {}",
                if joined.is_empty() {
                    "none".to_string()
                } else {
                    joined
                }
            );
        }
        let signals = kpi("signals");
        if signals.truthy() {
            println!("Signals:");
            if let Some(items) = signals.as_array() {
                for signal in items {
                    println!(
                        "- {} {}: {}",
                        signal.get("status").unwrap_or(&Value::Null).py_str(),
                        signal.get("code").unwrap_or(&Value::Null).py_str(),
                        signal.get("message").unwrap_or(&Value::Null).py_str(),
                    );
                }
            }
        }
        let suggestions = kpi("suggestions");
        if suggestions.truthy() {
            println!("Suggestions:");
            if let Some(items) = suggestions.as_array() {
                for suggestion in items {
                    println!(
                        "- {}: {}",
                        suggestion.get("code").unwrap_or(&Value::Null).py_str(),
                        suggestion.get("message").unwrap_or(&Value::Null).py_str(),
                    );
                }
            }
        }
    }
    if freshness
        .get("override_exists")
        .map(Value::truthy)
        .unwrap_or(false)
    {
        println!("Override freshness:");
        println!(
            "- regeneration_required: {}",
            if freshness
                .get("regeneration_required")
                .map(Value::truthy)
                .unwrap_or(false)
            {
                "yes"
            } else {
                "no"
            }
        );
        if freshness
            .get("stale_targets")
            .map(Value::truthy)
            .unwrap_or(false)
        {
            println!(
                "- stale_targets: {}",
                join_str_list(freshness.get("stale_targets"))
            );
        }
    }
    let recent_events = field("recent_events");
    if recent_events.truthy() {
        println!("Recent events:");
        if let Some(items) = recent_events.as_array() {
            let tail_start = items.len().saturating_sub(5);
            for event in &items[tail_start..] {
                println!(
                    "- {} {}",
                    event.get("timestamp").unwrap_or(&Value::Null).py_str(),
                    event.get("event_type").unwrap_or(&Value::Null).py_str(),
                );
            }
        }
    }
    if check_signals && experience_report_has_attention(&report) {
        return 1;
    }
    0
}
