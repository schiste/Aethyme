//! Seeding the compaction backfill.

use super::*;

impl Broker {
    /// Apply bounded backoff to both the stock seed and currently due rows.
    /// The request rows remain durable and are still subject to fresh proof.
    pub(in super::super) fn defer_auto_compact_checkout_worker(
        &mut self,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let now = now_ms();
        let retry_after = now.saturating_add(retry_ms);
        if self.compact_checkout_backfill_pending()? {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
                &retry_after.to_string(),
            )?;
        }
        // Store limits each batch to 128 rows. Repeating a bounded number of
        // times also cools down the current stock burst without walking
        // session history on an ordinary broker open.
        for _ in 0..8 {
            let due = self.store().due_checkout_cleanup_compactions(now, 128)?;
            if due.is_empty() {
                break;
            }
            self.store()
                .defer_checkout_cleanup_compactions(&due, retry_after, now)?;
        }
        self.write_artifact_sweep_worker_status(reason)
    }

    /// Reconcile the crash window after a verified checkout removal and the
    /// terminal session-row update. This never removes paths: only an exact
    /// terminal row whose recorded path is now absent can have its outbox
    /// obligations acknowledged.
    pub(in super::super) fn reconcile_terminal_checkout_cleanup_requests(
        &mut self,
        now: i64,
    ) -> Result<usize, BrokerOpError> {
        let terminal_ids = self.store().pending_terminal_checkout_cleanup_ids(
            now,
            0,
            AUTO_COMPACT_BACKFILL_PAGE_SIZE,
        )?;
        let mut completed = 0usize;
        for session_id in terminal_ids {
            let session = match self.store().session(session_id) {
                Ok(session)
                    if session.status == crate::SessionStatus::Cleaned
                        && session.cleanup_state == crate::SessionCleanupState::Cleaned =>
                {
                    session
                }
                _ => {
                    self.store()
                        .defer_terminal_checkout_cleanup_reconciliation(&[session_id], now)?;
                    continue;
                }
            };
            let path = Path::new(&session.worktree_path);
            match std::fs::symlink_metadata(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    completed = completed.saturating_add(
                        self.store()
                            .complete_checkout_cleanup_requests_after_removal(&[session_id], now)?,
                    );
                }
                Ok(_) | Err(_) => {
                    self.store()
                        .defer_terminal_checkout_cleanup_reconciliation(&[session_id], now)?;
                }
            }
        }
        Ok(completed)
    }

    /// Seed witnessed legacy Spawned rows from the complete bounded path
    /// index. The Store rechecks origin, terminal state, cleanup state and
    /// ownership witness transactionally before it creates any request.
    pub(in super::super) fn seed_compact_checkout_backfill_pagewise(
        &mut self,
        request_generation: i64,
        high_water_session_id: i64,
        deadline: Instant,
        grace_hours: u32,
    ) -> Result<(bool, usize), BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if requested != request_generation || completed >= request_generation {
            return Ok((false, 0));
        }

        let stored_high_water = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY)?
            .and_then(|value| value.parse::<i64>().ok());
        let high_water = stored_high_water.unwrap_or(high_water_session_id);
        if stored_high_water.is_none() {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY,
                &high_water.to_string(),
            )?;
        }
        let mut after = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut scheduled = 0usize;
        while after < high_water && Instant::now() < deadline {
            let rows = self.store().cleanup_cohort_indexed_rows_page(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                after,
                AUTO_COMPACT_BACKFILL_PAGE_SIZE,
            )?;
            let rows = rows
                .into_iter()
                .take_while(|row| row.session_id <= high_water)
                .collect::<Vec<_>>();
            let Some(last) = rows.last().map(|row| row.session_id) else {
                after = high_water;
                self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, &after.to_string())?;
                break;
            };
            let closed_ids = rows
                .iter()
                .filter(|row| row.cleanup_state == "closed")
                .map(|row| row.session_id)
                .collect::<Vec<_>>();
            if !closed_ids.is_empty() {
                scheduled = scheduled.saturating_add(
                    self.store().request_closed_spawned_checkout_compactions(
                        &closed_ids,
                        grace_hours,
                        now_ms(),
                    )?,
                );
            }
            after = last;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, &after.to_string())?;
        }

        if after >= high_water {
            let current_requested = self
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            let current_completed = self
                .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            if current_requested == request_generation
                && current_completed < request_generation
                && load_retention_policy(self.main_root())?.compact_closed_worktrees
            {
                self.artifact_sweep_meta_set(
                    AUTO_COMPACT_BACKFILL_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY, "")?;
                return Ok((true, scheduled));
            }
        }
        Ok((false, scheduled))
    }
}
