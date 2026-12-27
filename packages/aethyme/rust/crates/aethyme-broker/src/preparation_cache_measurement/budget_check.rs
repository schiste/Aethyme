//! What a budget check records about measurements it used or lacked.

use super::*;

impl Broker {
    /// After a foreground budget check: note a decision taken from a
    /// background measurement and queue what the outcome calls for.
    pub(crate) fn follow_up_shared_cache_budget_check(
        &mut self,
        outcome: Option<&str>,
        repository: &str,
        cache_root: &Path,
        budget_bytes: u64,
        used: Option<&SharedCacheMeasurement>,
    ) -> Option<SharedCacheBackgroundMeasurementReport> {
        let outcome = outcome?;
        let now = now_ms();
        if let Some(measurement) = used.filter(|_| outcome.ends_with("_background")) {
            self.note_shared_cache_measurement_used(now);
            let age_ms = measurement.age_ms(now);
            let decided_by = SharedCacheMeasurementUse {
                outcome: measurement.outcome,
                bytes: measurement.bytes,
                entries: measurement.entries,
                complete: measurement.complete,
                completed_at_ms: measurement.completed_at_ms,
                age_ms,
            };
            // A rotated store needs no refresh. A kept one is still too large
            // to measure in the foreground: refresh it in the last quarter of
            // its trust, so the next checks find a fresh result without a
            // full walk every hour.
            let refresh_due =
                age_ms.saturating_mul(4) >= measurement.trusted_for_ms.saturating_mul(3);
            let queued = (outcome == "within_budget_background"
                && refresh_due
                && self.queue_shared_cache_measurement(
                    repository,
                    cache_root,
                    budget_bytes,
                    "refresh",
                ))
            .then(|| "refresh".to_string());
            return Some(SharedCacheBackgroundMeasurementReport {
                decided_by: Some(decided_by),
                queued,
            });
        }
        if outcome.starts_with("inconclusive") {
            let queued = self
                .queue_shared_cache_measurement(repository, cache_root, budget_bytes, outcome)
                .then(|| outcome.to_string());
            return queued.map(|queued| SharedCacheBackgroundMeasurementReport {
                decided_by: None,
                queued: Some(queued),
            });
        }
        None
    }

    fn note_shared_cache_measurement_used(&mut self, now: i64) {
        let (Some(raw), Some(mut result)) = self.read_measurement_result() else {
            return;
        };
        result.used_at_ms = Some(now);
        result.times_used = result.times_used.saturating_add(1);
        let written = serde_json::to_string(&result)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_compare_and_set(RESULT_KEY, Some(&raw), &value)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the shared-cache measurement use", written);
    }

    /// An interrupted walk breaks a run of over-budget walks: the next one
    /// must be confirmed again.
    pub(super) fn reset_over_budget_confirmation(&mut self) {
        let (Some(raw), Some(mut result)) = self.read_measurement_result() else {
            return;
        };
        if result.outcome != MeasurementOutcome::OverBudget || result.over_budget_walks == 0 {
            return;
        }
        result.over_budget_walks = 0;
        result.over_budget_confirmed = false;
        let written = serde_json::to_string(&result)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_compare_and_set(RESULT_KEY, Some(&raw), &value)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("reset the over-budget confirmation", written);
    }

    /// Update the repeated-inconclusive record after a background walk: a
    /// result that decides resets it (the status notice clears), anything
    /// else is noted in it so the notice says why it is still unmeasured.
    pub(super) fn note_background_measurement_on_inconclusive_record(
        &mut self,
        settled: Option<&SharedCacheMeasurement>,
        note: String,
    ) {
        let Some(mut record) = self
            .store_ref()
            .meta_get(super::super::SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY)
            .ok()
            .flatten()
            .and_then(|value| {
                serde_json::from_str::<SharedCacheInventoryInconclusive>(&value).ok()
            })
        else {
            return;
        };
        if record.consecutive == 0 {
            return;
        }
        if let Some(settled) = settled {
            record.consecutive = 0;
            record.last_at_ms = settled.completed_at_ms;
            record.outcome = format!("{}_background", settled.outcome.as_str());
            record.entries_seen = settled.entries;
            record.bytes_seen = settled.bytes;
            record.elapsed_ms = settled.duration_ms;
        }
        record.background_measurement = Some(note);
        let written = serde_json::to_string(&record)
            .map_err(|error| error.to_string())
            .and_then(|value| {
                self.store()
                    .meta_set(
                        super::super::SHARED_CACHE_INVENTORY_INCONCLUSIVE_KEY,
                        &value,
                    )
                    .map_err(|error| error.to_string())
            });
        crate::warn_unrecorded("record the background measurement on the notice", written);
    }
}
