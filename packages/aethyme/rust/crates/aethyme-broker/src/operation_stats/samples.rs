//! Timing and lane decisions of one operation.

use super::*;

impl NarrowLaneDecisionCounts {
    pub(super) fn count(&mut self, unavailable_reason: Option<&str>) {
        match unavailable_reason {
            None => self.taken_count += 1,
            Some(reason) => {
                self.unavailable_count += 1;
                *self
                    .unavailable_by_reason
                    .entry(reason.to_owned())
                    .or_default() += 1;
            }
        }
    }
}

pub(super) fn operation_timing(operation: &CoordinatedOperation) -> Option<Timing> {
    let details =
        serde_json::from_str::<serde_json::Value>(operation.details_json.as_deref()?).ok()?;
    let timing = details.get("coordination_timing")?;
    Some(Timing {
        lock_key: timing.get("lock_key")?.as_str()?.to_owned(),
        wait_started_at: timing.get("lock_wait_started_at").and_then(as_i64),
        acquired_at: timing.get("lock_acquired_at").and_then(as_i64),
        released_at: timing.get("lock_released_at").and_then(as_i64),
        queue_wait_ms: timing.get("queue_wait_ms").and_then(as_i64),
        lock_hold_ms: timing.get("lock_hold_ms").and_then(as_i64),
        hooks_outside_lock: timing
            .get("hooks_outside_lock")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        ref_determination_ms: timing.get("ref_determination_ms").and_then(as_i64),
        ref_determination_succeeded: timing
            .get("ref_determination_succeeded")
            .and_then(serde_json::Value::as_bool),
        narrow_lane: narrow_lane_decision(timing),
    })
}

fn narrow_lane_decision(timing: &serde_json::Value) -> Option<(String, Option<String>)> {
    let kind = timing.get("narrow_lane_kind")?.as_str()?.to_owned();
    match timing.get("narrow_lane")?.as_str()? {
        "taken" => Some((kind, None)),
        "unavailable" => Some((
            kind,
            Some(
                timing
                    .get("narrow_lane_unavailable_reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned(),
            ),
        )),
        _ => None,
    }
}

fn as_i64(value: &serde_json::Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|value| i64::try_from(value).ok()))
}
