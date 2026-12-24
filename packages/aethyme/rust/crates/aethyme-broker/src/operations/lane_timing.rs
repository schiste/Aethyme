//! Coordination timing of a lane.

use super::*;

/// Time from the start of the lock wait to the moment the last lock was
/// held. The final lock's own wait alone hid every earlier lane (a 15 s
/// common-directory wait was journaled as `queue_wait_ms: 0`).
fn total_queue_wait_ms(lock: &RepositoryWriteLock, lock_wait_started_at: Option<i64>) -> i64 {
    lock_wait_started_at
        .map_or(lock.queue_wait_ms, |started| {
            lock.acquired_at_ms
                .saturating_sub(started)
                .max(lock.queue_wait_ms)
        })
        .max(0)
}

pub(super) fn coordination_timing_value(
    lock_key: &str,
    lock_wait_started_at: Option<i64>,
    lock: Option<&RepositoryWriteLock>,
    hooks_outside_lock: bool,
    ref_determination: Option<RefDeterminationMeasurement>,
    lanes: &LaneTelemetry,
) -> serde_json::Value {
    let (lock_acquired_at, queue_wait_ms, lock_queue_wait_ms, lock_hold_ms) = match lock {
        Some(lock) => (
            Some(lock.acquired_at_ms),
            Some(total_queue_wait_ms(lock, lock_wait_started_at)),
            Some(lock.queue_wait_ms),
            Some(lock.hold_duration_ms()),
        ),
        // Refused before the last lock: the wait so far.
        None => (
            None,
            lock_wait_started_at.map(|started| unix_now_ms().saturating_sub(started).max(0)),
            None,
            None,
        ),
    };
    let mut timing = json!({
        "schema_version": 1,
        "lock_key": lock_key,
        "lock_wait_started_at": lock_wait_started_at,
        "lock_acquired_at": lock_acquired_at,
        "lock_released_at": lock.map(|_| unix_now_ms()),
        "queue_wait_ms": queue_wait_ms,
        "lock_queue_wait_ms": lock_queue_wait_ms,
        "lock_hold_ms": lock_hold_ms,
        "hooks_outside_lock": hooks_outside_lock,
        "wide_intent_wait_ms": lanes.wide_intent_wait_ms,
        "git_common_lane_wait_ms": lanes.git_common_lane_wait_ms,
        "local_ref_lane_wait_ms": lanes.local_ref_lane_wait_ms,
        "repository_lane_wait_ms": lanes.repository_lane_wait_ms,
        "ref_determination_ms": ref_determination.map(|measurement| measurement.duration_ms),
        "ref_determination_succeeded": ref_determination.map(|measurement| measurement.succeeded),
    });
    if let (Some(lane), Some(map)) = (lanes.narrow_lane, timing.as_object_mut()) {
        lane.record(map);
    }
    timing
}

pub(super) fn add_coordination_timing(
    details: &mut serde_json::Value,
    lock_key: &str,
    lock_wait_started_at: Option<i64>,
    lock: Option<&RepositoryWriteLock>,
    hooks_outside_lock: bool,
    ref_determination: Option<RefDeterminationMeasurement>,
    lanes: &LaneTelemetry,
) {
    let Some(details) = details.as_object_mut() else {
        return;
    };
    details.insert(
        "coordination_timing".into(),
        coordination_timing_value(
            lock_key,
            lock_wait_started_at,
            lock,
            hooks_outside_lock,
            ref_determination,
            lanes,
        ),
    );
}
