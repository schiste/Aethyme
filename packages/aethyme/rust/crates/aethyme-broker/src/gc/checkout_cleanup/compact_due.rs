//! Whether compaction has work.

use super::*;

impl Broker {
    /// Detect the opt-in edge and queue a durable one-time stock backfill.
    /// This is metadata-only on broker open; path enumeration stays in the
    /// detached worker.
    pub(in super::super) fn reconcile_compact_checkout_backfill(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        let enabled_marker = self.artifact_sweep_meta_get(AUTO_COMPACT_POLICY_ENABLED_KEY)?;
        if !policy.compact_closed_worktrees {
            if enabled_marker.as_deref() != Some("0") {
                self.artifact_sweep_meta_set(AUTO_COMPACT_POLICY_ENABLED_KEY, "0")?;
            }
            return Ok(false);
        }

        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if enabled_marker.as_deref() != Some("1") && requested <= completed {
            let generation = now_ms()
                .max(requested.saturating_add(1))
                .max(completed.saturating_add(1))
                .max(1);
            // Reset the cursor first. If the process stops before the request
            // write, the next opt-in observation repeats these harmless
            // resets; a durable generation can never inherit a completed
            // cursor from the prior opt-in.
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_CURSOR_KEY, "0")?;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_HIGH_WATER_KEY, "")?;
            self.artifact_sweep_meta_set(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY, "")?;
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_REQUESTED_KEY,
                &generation.to_string(),
            )?;
        }
        if enabled_marker.as_deref() != Some("1") {
            self.artifact_sweep_meta_set(AUTO_COMPACT_POLICY_ENABLED_KEY, "1")?;
        }
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    pub(in super::super) fn compact_checkout_backfill_pending(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    pub(in super::super) fn compact_checkout_work_pending(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        if !policy.compact_closed_worktrees {
            return Ok(false);
        }
        Ok(self.compact_checkout_backfill_pending()?
            || self
                .store()
                .next_pending_checkout_compaction_at()?
                .is_some())
    }

    pub(in super::super) fn compact_checkout_work_due(
        &mut self,
        now: i64,
    ) -> Result<bool, BrokerOpError> {
        let policy = load_retention_policy(self.main_root())?;
        if !policy.compact_closed_worktrees {
            return Ok(false);
        }
        let retry_after = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok());
        let next_outbox_due = self.store().next_pending_checkout_compaction_at()?;
        Ok(compact_checkout_pending_is_due(
            self.compact_checkout_backfill_pending()?,
            retry_after,
            next_outbox_due,
            now,
        ))
    }
}
