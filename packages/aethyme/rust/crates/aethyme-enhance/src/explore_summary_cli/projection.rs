//! Projecting an Explore answer onto a bounded summary.

use super::*;

/// Keys copied out of each subsystem lane, in Python tuple order.
const SUBSYSTEM_KEYS: [&str; 7] = [
    "rank",
    "id",
    "label",
    "role",
    "confidence",
    "token_subsystems",
    "missing_coverage_warnings",
];

const MAX_LANES: usize = 3;

const MAX_TARGETS_PER_LANE: usize = 2;

const MAX_TARGETS: usize = 6;

const MAX_VERIFICATION_STEPS: usize = 3;

/// The compact projection. Pure so the parity tests can drive it directly.
pub fn project(document: &Value) -> Value {
    let lanes: Vec<&Value> = document
        .get("subsystems")
        .and_then(Value::as_array)
        .map(|items| items.iter().take(MAX_LANES).collect())
        .unwrap_or_default();

    let subsystems = Value::Array(
        lanes
            .iter()
            .map(|lane| {
                Value::Object(
                    SUBSYSTEM_KEYS
                        .iter()
                        .map(|key| {
                            (
                                (*key).to_string(),
                                lane.get(key).cloned().unwrap_or(Value::Null),
                            )
                        })
                        .collect(),
                )
            })
            .collect(),
    );

    let mut targets = Vec::new();
    for lane in &lanes {
        let lane_targets = lane
            .get("top_verification_targets")
            .and_then(Value::as_array)
            .map(|items| items.as_slice())
            .unwrap_or(&[]);
        for target in lane_targets.iter().take(MAX_TARGETS_PER_LANE) {
            // `if isinstance(target, dict)` — anything else is skipped.
            if !target.is_object() {
                continue;
            }
            // `dict(target)` keeps the source key order; `setdefault`
            // appends `subsystem` at the end only when it is absent.
            let mut row = target.clone();
            if row.get("subsystem").is_none() {
                row.set("subsystem", lane_subsystem_label(lane));
            }
            targets.push(row);
        }
    }
    targets.truncate(MAX_TARGETS);

    let verification_steps = document
        .get("verification_steps")
        .and_then(Value::as_array)
        .map(|items| items.iter().take(MAX_VERIFICATION_STEPS).cloned().collect())
        .unwrap_or_default();

    let readiness = document
        .get("observability")
        .and_then(|observability| observability.get("readiness"))
        .cloned()
        .unwrap_or(Value::Null);

    Value::Object(vec![
        (
            "safe_to_use_as_answer".to_string(),
            document
                .get("safe_to_use_as_answer")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        (
            "trust_policy".to_string(),
            document.get("trust_policy").cloned().unwrap_or(Value::Null),
        ),
        ("subsystems".to_string(), subsystems),
        (
            "top_verification_targets".to_string(),
            Value::Array(targets),
        ),
        (
            "verification_steps".to_string(),
            Value::Array(verification_steps),
        ),
        (
            "observability".to_string(),
            Value::Object(vec![("readiness".to_string(), readiness)]),
        ),
    ])
}

/// `lane.get("role") or lane.get("id")` — Python truthiness, so an empty
/// string (or `0`, `[]`, `null`, missing) role falls through to the id.
fn lane_subsystem_label(lane: &Value) -> Value {
    match lane.get("role") {
        Some(role) if role.truthy() => role.clone(),
        _ => lane.get("id").cloned().unwrap_or(Value::Null),
    }
}
