//! Recording durations measured by the caller.

use super::*;

/// Add one occurrence of `name` lasting `elapsed`.
pub(crate) fn add(name: &'static str, elapsed: Duration) {
    let end = Instant::now();
    record(name, end.checked_sub(elapsed).unwrap_or(end), end);
}

/// Keep a breakdown of time already measured without adding another interval.
pub(crate) fn add_breakdown(name: &'static str, micros: u64) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add_total(name, micros);
        }
    });
}

pub(super) fn record(name: &'static str, start: Instant, end: Instant) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add(name, start, end);
            if accumulated.latency_enabled {
                let thread_id = accumulated.thread_key(std::thread::current().id());
                let parent_span_id = accumulated.parent_for_thread(thread_id).or(recorder.1);
                let span_id = accumulated.next_open;
                accumulated.next_open = accumulated.next_open.saturating_add(1);
                accumulated.add_latency_interval(RecordedInterval {
                    name,
                    started: start,
                    ended: end,
                    thread_id,
                    span_id,
                    parent_span_id,
                    bucket: crate::latency_attribution::Bucket::for_operation(name),
                });
            }
        }
    });
}

/// Record a duration that was configured or granted (a budget, a reserve,
/// a retry delay), not one that elapsed. It must not go into
/// `phase_timings_ms`, where it would be summed as time spent: on the busiest
/// repository `landed_proof_session_budget_doubled` summed to 1,617,540 s
/// over 21 worker runs. The occurrence is counted (`phase_counts`, with a
/// zero timing) and the value goes to the `phase_values_ms` attachment, the
/// largest seen per name.
pub(crate) fn value(name: &'static str, configured: Duration) {
    add(name, Duration::ZERO);
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            let millis = u64::try_from(configured.as_millis()).unwrap_or(u64::MAX);
            let values = accumulated
                .attachments
                .entry("phase_values_ms")
                .or_insert_with(|| serde_json::Value::Object(Default::default()));
            if let serde_json::Value::Object(fields) = values {
                let largest = fields
                    .get(name)
                    .and_then(serde_json::Value::as_u64)
                    .map_or(millis, |seen| seen.max(millis));
                fields.insert(name.to_string(), largest.into());
            }
        }
    });
}

/// Accumulate one occurrence of `elapsed` under `key` in the attachment
/// `name`: `{key: {"count", "total_ms", "max_ms"}}`. For a breakdown whose
/// keys are not known in advance (which claim held a lock, say). `key` must
/// name an operation, never a path or an id. Free when no command is
/// recording.
pub(crate) fn add_keyed(name: &'static str, key: &str, elapsed: Duration) {
    ACTIVE.with(|active| {
        if let Some(recorder) = active.borrow().as_ref()
            && let Ok(mut accumulated) = recorder.0.lock()
        {
            accumulated.add_keyed(name, key, elapsed);
        }
    });
}
