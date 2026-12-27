//! Adding occurrences into the accumulated totals.

use super::*;

impl Accumulated {
    /// See [`add_keyed`]; under the caller's lock, in this recorder.
    pub(super) fn add_keyed(&mut self, name: &'static str, key: &str, elapsed: Duration) {
        let millis = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        let object = self
            .attachments
            .entry(name)
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if let serde_json::Value::Object(keys) = object {
            let entry = keys
                .entry(key.to_string())
                .or_insert_with(|| serde_json::json!({"count": 0, "total_ms": 0, "max_ms": 0}));
            let read = |entry: &serde_json::Value, field: &str| {
                entry
                    .get(field)
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0)
            };
            let updated = serde_json::json!({
                "count": read(entry, "count").saturating_add(1),
                "total_ms": read(entry, "total_ms").saturating_add(millis),
                "max_ms": read(entry, "max_ms").max(millis),
            });
            *entry = updated;
        }
    }

    pub(super) fn add_total(&mut self, name: &'static str, micros: u64) {
        let entry = self.totals.entry(name).or_default();
        entry.micros = entry.micros.saturating_add(micros);
        entry.count += 1;
    }

    pub(super) fn add(&mut self, name: &'static str, start: Instant, end: Instant) {
        self.add_total(
            name,
            end.saturating_duration_since(start).as_micros() as u64,
        );
        if matches!(
            name,
            "subprocess_git"
                | "subprocess_other"
                | "review_on_push_child_wait"
                | "child_execution"
                | "cleanup_execution"
        ) {
            self.intervals.push((start, end, true));
        } else if is_queue_wait(name) {
            self.intervals.push((start, end, false));
        }
    }
}

/// Whether a span is time the whole command stood still for something held
/// elsewhere. A wait named for what it waits on (`…_lock_wait`, `…_lane_wait`,
/// `…_slot_wait`, `…_capacity_wait`) counts by its name, so a new one needs
/// no entry here.
fn is_queue_wait(name: &str) -> bool {
    match name {
        // One gate waits for its owner while others run: that time is theirs.
        "gate_owner_lock_wait" => false,
        "shared_cache_wait_exhausted"
        | "shared_cache_waited_for_fill"
        | "operation_outcome_record_wait"
        | "gate_verdict_wait"
        | "broker_db_busy_wait"
        | "resource_acquisition" => true,
        _ => name.strip_suffix("_wait").is_some_and(|held| {
            let held = held
                .strip_suffix("_promoted")
                .or_else(|| held.strip_suffix("_bounded"))
                .unwrap_or(held);
            ["_lock", "_lane", "_slot", "_capacity"]
                .iter()
                .any(|kind| held.ends_with(kind))
        }),
    }
}
