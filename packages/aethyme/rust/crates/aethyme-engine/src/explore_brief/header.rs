//! The header and lane lines of a brief.

use super::*;

pub(super) fn header(answer: &Value) -> String {
    let safe = answer
        .get("safe_to_use_as_answer")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let trust = answer
        .pointer("/trust_policy/trust_policy")
        .and_then(Value::as_str)
        .unwrap_or("verify_before_use");
    let readiness = answer
        .pointer("/observability/readiness/status")
        .and_then(Value::as_str);
    let mode = answer
        .pointer("/observability/readiness/mode")
        .and_then(Value::as_str);
    let status = answer.get("status").and_then(Value::as_str);
    let mut facts = vec![
        format!("trust={trust}"),
        format!("safe_to_use_as_answer={safe}"),
    ];
    if let Some(status) = status {
        facts.push(format!("status={status}"));
    }
    match (readiness, mode) {
        (Some(readiness), Some(mode)) => facts.push(format!("readiness={readiness} ({mode})")),
        (Some(readiness), None) => facts.push(format!("readiness={readiness}")),
        _ => {}
    }
    format!(
        "Explore — a navigation aid, not an answer; verify the spans below before relying on them. {}",
        facts.join(", ")
    )
}

pub(super) fn lane_line(lane: &Value) -> String {
    let rank = lane
        .get("rank")
        .and_then(Value::as_u64)
        .map(|rank| format!("{rank}. "))
        .unwrap_or_default();
    let label = lane
        .get("label")
        .and_then(Value::as_str)
        .or_else(|| lane.get("id").and_then(Value::as_str))
        .unwrap_or("(unnamed)");
    let mut facts = Vec::new();
    if let Some(role) = lane.get("role").and_then(Value::as_str) {
        facts.push(role.to_string());
    }
    if let Some(confidence) = lane.get("confidence").and_then(Value::as_f64) {
        facts.push(format!("confidence {confidence:.2}"));
    }
    let warnings = lane
        .get("missing_coverage_warnings")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    if warnings > 0 {
        facts.push(format!("{warnings} coverage warning(s)"));
    }
    if facts.is_empty() {
        format!("{rank}{label}")
    } else {
        format!("{rank}{label} [{}]", facts.join(", "))
    }
}
