//! The index of the cleanup cohort.

use super::*;

impl Broker {
    /// The cleanup cohort index the compaction lane works from.
    ///
    /// A complete index is reused as it is. Database changes reach it through
    /// the session triggers' dirty rows, which are re-walked alone; rows whose
    /// path did not resolve are marked dirty and re-walked alone. A full
    /// filesystem re-verification lap is rewound at most once per
    /// [`CLEANUP_COHORT_FULL_LAP_INTERVAL`], so a symlink or mount change
    /// that leaves SQLite untouched is still seen eventually. This is safe
    /// because the index never authorizes a removal on its own: every
    /// checkout this lane removes goes through
    /// `cleanup_after_recovery_archive_for_retirement`, which takes the
    /// lifecycle claim and, before removing, re-resolves every indexed raw
    /// path from the filesystem (`cleanup_cohort_filesystem_aliases_match`)
    /// and refuses on any difference, unresolved row or pending dirty row.
    /// A stale index can therefore only defer a removal.
    ///
    /// Each page is paced by the worker's unattended pacer; the walk stops at
    /// `deadline` or for critical memory pressure and resumes next pass.
    pub(in super::super) fn compaction_cleanup_cohort_index(
        &mut self,
        deadline: Instant,
    ) -> Result<Option<crate::store::cleanup_cohort::CleanupCohortScanState>, BrokerOpError> {
        let _span = crate::phase_telemetry::span("auto_compact_cohort_index");
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let current = self.store().cleanup_cohort_scan_state(namespace)?;
        #[cfg(test)]
        if let Some(hook) = AFTER_COHORT_INDEX_READ_FOR_TEST.with(|hook| hook.borrow_mut().take()) {
            hook(self);
        }
        let walk_time = Instant::now() < deadline;
        let now = now_ms();
        // Only an elapsed re-verification interval may start a new lap; every
        // other reason catches the stored lap up and keeps it, even if a
        // foreground walker completed it since `current` was read.
        let (reason, may_rewind) = match current {
            Some(state)
                if walk_time
                    && state.complete
                    && state.unresolved_rows > 0
                    && self.retry_unresolved_cleanup_cohort_rows(now)? > 0 =>
            {
                ("auto_compact_cohort_index_walk_unresolved_rows", false)
            }
            Some(state) if state.complete => {
                let verified_at =
                    self.cleanup_cohort_lap_verified_at(state.alias_refresh_generation, now)?;
                let due = interval_elapsed(verified_at, now, cleanup_cohort_full_lap_interval_ms());
                if !due || !walk_time {
                    if !walk_time && (due || state.unresolved_rows > 0) {
                        crate::phase_telemetry::add(
                            "auto_compact_cohort_index_catch_up_skipped_no_time",
                            Duration::ZERO,
                        );
                    }
                    crate::phase_telemetry::add("auto_compact_cohort_index_reused", Duration::ZERO);
                    return Ok(Some(state));
                }
                ("auto_compact_cohort_index_walk_interval_elapsed", true)
            }
            Some(state) if state.pending_dirty_rows > 0 => {
                ("auto_compact_cohort_index_walk_dirty_rows", false)
            }
            _ => ("auto_compact_cohort_index_walk_incomplete", false),
        };
        if !walk_time {
            crate::phase_telemetry::add(
                "auto_compact_cohort_index_catch_up_skipped_no_time",
                Duration::ZERO,
            );
            return Ok(current);
        }
        crate::phase_telemetry::add(reason, Duration::ZERO);
        let mut latest = current;
        let mut last_progress_sequence = None;
        let mut first = true;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            // A rewind starts at most one lap; later calls resume it.
            let progress =
                self.refresh_cleanup_cohort_aliases_paced(Some(deadline), may_rewind && first)?;
            first = false;
            latest = progress.state;
            let Some(state) = progress.state else {
                break;
            };
            if state.complete
                || progress.pressure_stopped
                || last_progress_sequence == Some(state.progress_sequence)
            {
                break;
            }
            last_progress_sequence = Some(state.progress_sequence);
        }
        if let Some(state) = latest.filter(|state| state.complete) {
            self.cleanup_cohort_lap_verified_at(state.alias_refresh_generation, now_ms())?;
        }
        Ok(latest)
    }
}
