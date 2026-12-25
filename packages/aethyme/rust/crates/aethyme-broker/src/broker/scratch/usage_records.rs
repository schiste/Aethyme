//! Measuring and recording how much scratch sessions use.

use super::*;

impl Broker {
    /// Measure the live scratch directories and write this repository's
    /// scratch usage into the storage ledger; `freed` is what the deleter
    /// freed removing scratch directories in this run.
    ///
    /// The walk is a lap spread over passes ([`MeasureLap`]): a pass walks
    /// the records after where the lap stopped, in key order, within
    /// [`SCRATCH_MEASURE_BUDGET`] (at least one), and a new lap starts only
    /// [`SCRATCH_MEASURE_INTERVAL_MS`] after the last one went round. On the
    /// busiest repository the previous walk, from the first record every
    /// pass, spent its whole 2 s on every pass, never went round, and so
    /// reported only the first records' bytes, always as partial. Between
    /// laps a pass walks nothing. The ledger shows the last complete lap
    /// (the lap in progress, as partial, until one went round); the counts
    /// of directories, kept and refused come from the records every pass.
    pub(crate) fn record_session_scratch_usage(&self, freed: u64) {
        let _span = crate::phase_telemetry::span("session_scratch_measure");
        let freed_total = self
            .store_ref()
            .meta_get(SESSION_SCRATCH_FREED_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0)
            .saturating_add(freed);
        if freed > 0 {
            crate::warn_unrecorded(
                "record bytes freed from scratch directories",
                self.store_ref()
                    .meta_set(SESSION_SCRATCH_FREED_KEY, &freed_total.to_string()),
            );
        }
        let records = self.session_scratch_records();
        let now_ms = crate::clock::epoch_ms();
        let mut lap: MeasureLap = self.meta_json(SESSION_SCRATCH_MEASURE_KEY);
        let due = measure_due(&lap, now_ms);
        let mut measured = 0_usize;
        if due {
            if lap.started_ms.is_none() {
                crate::phase_telemetry::add("session_scratch_measure_lap_started", Duration::ZERO);
                lap.started_ms = Some(now_ms);
                lap.after = None;
                lap.so_far = MeasureTotals::default();
            }
            let deadline = Instant::now() + SCRATCH_MEASURE_BUDGET;
            let mut went_round = true;
            let after = lap.after.clone();
            for (key, record) in records
                .iter()
                .filter(|(key, _)| after.as_deref().is_none_or(|after| key.as_str() > after))
            {
                if measured > 0 && (Instant::now() >= deadline || measured >= measured_per_pass()) {
                    went_round = false;
                    break;
                }
                measured += 1;
                let (bytes, complete) = {
                    let _walk = crate::phase_telemetry::span("session_scratch_measure_record");
                    crate::session_scratch::measure(&record.path(), deadline)
                };
                let totals = &mut lap.so_far;
                totals.measured += 1;
                totals.partial |= !complete;
                totals.bytes = totals.bytes.saturating_add(bytes);
                if bytes > totals.largest_bytes {
                    totals.largest_bytes = bytes;
                    totals.largest_session_id = Some(record.session_id);
                }
                // Finished command runs awaiting removal, from their markers
                // (sizes measured at finish; nothing is walked again here).
                for finished in
                    crate::session_scratch::finished_runs(record, FINISHED_RUNS_COUNTED_MAX)
                {
                    totals.finished_runs += 1;
                    totals.finished_run_bytes = totals
                        .finished_run_bytes
                        .saturating_add(finished.marker.bytes);
                }
                lap.after = Some(key.clone());
            }
            if went_round {
                crate::phase_telemetry::add(
                    "session_scratch_measure_lap_completed",
                    Duration::ZERO,
                );
                lap.last = Some(std::mem::take(&mut lap.so_far));
                lap.last_completed_ms = Some(now_ms);
                lap.started_ms = None;
                lap.after = None;
            }
            let stored = lap.clone();
            crate::warn_unrecorded(
                "record where the scratch measurement lap stopped",
                self.update_meta_json(SESSION_SCRATCH_MEASURE_KEY, |current: &mut MeasureLap| {
                    *current = stored.clone();
                }),
            );
        } else {
            crate::phase_telemetry::add("session_scratch_measure_not_due", Duration::ZERO);
        }
        let shown = lap.last.clone().unwrap_or_else(|| MeasureTotals {
            partial: true,
            ..lap.so_far.clone()
        });
        let usage = crate::storage_ledger::SessionScratchUsage {
            directories: records.len(),
            bytes: shown.bytes,
            largest_bytes: shown.largest_bytes,
            largest_session_id: shown.largest_session_id,
            kept: records
                .values()
                .filter(|record| record.keep.is_some())
                .count(),
            refused: records
                .values()
                .filter(|record| record.keep.as_deref().is_some_and(is_refusal_keep))
                .count(),
            partial: shown.partial,
            bytes_freed_total: freed_total,
            observed_at_ms: now_ms,
            finished_runs: shown.finished_runs,
            finished_run_bytes: shown.finished_run_bytes,
        };
        crate::phase_telemetry::attach(
            "session_scratch_usage",
            serde_json::json!({
                "directories": usage.directories,
                "bytes": usage.bytes,
                "largest_bytes": usage.largest_bytes,
                "kept": usage.kept,
                "refused": usage.refused,
                "partial": usage.partial,
                "bytes_freed_this_run": freed,
                "finished_runs": usage.finished_runs,
                "finished_run_bytes": usage.finished_run_bytes,
                "measure_due": due,
                "measured": measured,
                "lap_open": lap.started_ms.is_some(),
            }),
        );
        if let Some(host_state) = self.storage_context().host_state_dir.as_deref() {
            crate::warn_unrecorded(
                "record session scratch usage in the storage ledger",
                crate::storage_ledger::record_session_scratch_usage(
                    host_state,
                    &self.main_root().to_string_lossy(),
                    usage,
                ),
            );
        }
    }
}
