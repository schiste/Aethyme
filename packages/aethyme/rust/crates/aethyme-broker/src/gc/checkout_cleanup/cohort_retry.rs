//! Retrying unresolved rows and catching the index up.

use super::*;

impl Broker {
    /// Queue unresolved index rows for re-resolution, each at most once per
    /// [`CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL`] and at most
    /// [`CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS`] per pass, so a path that
    /// stays unresolvable does not bump the cleanup revision (which makes
    /// concurrent alias checks refuse) on every pass. A row whose session is
    /// gone is queued for removal, as the session delete trigger would have
    /// done; no discovery lap would ever remove it. Rows are read in a window
    /// of [`CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS`] that rotates from a stored
    /// cursor, so every unresolved row is eventually considered however many
    /// there are; only retries still inside their interval are remembered.
    /// Returns the rows queued; `0` means there is nothing to walk.
    pub(in super::super) fn retry_unresolved_cleanup_cohort_rows(
        &mut self,
        now: i64,
    ) -> Result<usize, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let cursor = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut window = self.store().cleanup_cohort_unresolved_rows(
            namespace,
            cursor,
            CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS,
        )?;
        if window.len() < CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS && cursor > 0 {
            // Wrap around to the rows before the cursor.
            let wrapped = self.store().cleanup_cohort_unresolved_rows(
                namespace,
                0,
                CLEANUP_COHORT_UNRESOLVED_SCAN_ROWS - window.len(),
            )?;
            window.extend(wrapped.into_iter().filter(|(id, _)| *id <= cursor));
        }
        let interval =
            i64::try_from(CLEANUP_COHORT_UNRESOLVED_RETRY_INTERVAL.as_millis()).unwrap_or(i64::MAX);
        let recorded = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY)?
            .and_then(|value| serde_json::from_str::<BTreeMap<i64, i64>>(&value).ok())
            .unwrap_or_default();
        // A retry time only matters while its interval runs; one in the
        // future (the clock stepped back) has expired.
        let mut retried: BTreeMap<i64, i64> = recorded
            .iter()
            .filter(|(_, at)| !interval_elapsed(**at, now, interval))
            .map(|(id, at)| (*id, *at))
            .collect();
        let mut live = Vec::new();
        let mut orphaned = Vec::new();
        let mut next_cursor = window.last().map_or(0, |(id, _)| *id);
        for (session_id, session_exists) in &window {
            if !session_exists {
                orphaned.push(*session_id);
            } else if retried.contains_key(session_id) {
                crate::phase_telemetry::add(
                    "auto_compact_cohort_index_unresolved_retry_skipped",
                    Duration::ZERO,
                );
            } else if live.len() < CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS {
                live.push(*session_id);
                if live.len() == CLEANUP_COHORT_UNRESOLVED_RETRY_ROWS {
                    // Start the next window right after the last row queued.
                    next_cursor = *session_id;
                }
            }
        }
        let marked = self
            .store()
            .mark_cleanup_cohort_rows_dirty(namespace, &live)?;
        for session_id in &live {
            retried.insert(*session_id, now);
            crate::phase_telemetry::add(
                "auto_compact_cohort_index_unresolved_retried",
                Duration::ZERO,
            );
        }
        let removed = self
            .store()
            .mark_orphaned_cleanup_cohort_rows_dirty(namespace, &orphaned)?;
        for _ in 0..removed {
            crate::phase_telemetry::add("auto_compact_cohort_index_orphaned_rows", Duration::ZERO);
        }
        if retried != recorded {
            let value = serde_json::to_string(&retried).map_err(|error| {
                BrokerOpError::InvalidStorageContext {
                    reason: format!("cannot encode cohort index retry times: {error}").into(),
                }
            })?;
            self.artifact_sweep_meta_set(CLEANUP_COHORT_UNRESOLVED_RETRIED_KEY, &value)?;
        }
        if next_cursor != cursor {
            self.artifact_sweep_meta_set(
                CLEANUP_COHORT_UNRESOLVED_CURSOR_KEY,
                &next_cursor.to_string(),
            )?;
        }
        Ok(marked.saturating_add(removed))
    }

    /// When the compaction lane first saw the complete lap
    /// `alias_refresh_generation`, recording `now` when it is a lap it has
    /// not seen. A lap another lane completed counts from when this lane
    /// first saw it.
    pub(in super::super) fn cleanup_cohort_lap_verified_at(
        &mut self,
        alias_refresh_generation: i64,
        now: i64,
    ) -> Result<i64, BrokerOpError> {
        let recorded = self
            .artifact_sweep_meta_get(CLEANUP_COHORT_LAP_VERIFIED_KEY)?
            .and_then(|value| {
                let (generation, at) = value.split_once(':')?;
                Some((generation.parse::<i64>().ok()?, at.parse::<i64>().ok()?))
            });
        if let Some((generation, at)) = recorded
            && generation == alias_refresh_generation
        {
            return Ok(at);
        }
        self.artifact_sweep_meta_set(
            CLEANUP_COHORT_LAP_VERIFIED_KEY,
            &format!("{alias_refresh_generation}:{now}"),
        )?;
        Ok(now)
    }

    /// Catch the cohort index up for a compaction pass that must end by
    /// `deadline`, leaving that pass its archive reserve and the time to
    /// take the host deleter pin. Called with neither the pin nor the GC
    /// lock held, so its paced waits hold back no other deleter and no
    /// foreground GC: the walk deletes nothing (the pin serializes deletions
    /// across repositories), and every index write is its own SQLite
    /// transaction that checks the cleanup revision, generation, alias lap
    /// and cursor (or a dirty row's revision) it read, so a concurrent writer
    /// makes it start over rather than corrupt the index. The pass then
    /// re-reads the index state under the GC lock and defers unless it is
    /// still complete.
    ///
    /// It has its own `budget` (at most [`COMPACT_INDEX_CATCH_UP_BUDGET`]),
    /// taken before the pass's own budget rather than out of it.
    pub(in super::super) fn compact_checkout_index_catch_up(
        &mut self,
        budget: Duration,
    ) -> Result<(), BrokerOpError> {
        if !load_retention_policy(self.main_root())?.compact_closed_worktrees {
            return Ok(());
        }
        let budget = budget.min(COMPACT_INDEX_CATCH_UP_BUDGET);
        self.compaction_cleanup_cohort_index(Instant::now() + budget)?;
        Ok(())
    }
}
