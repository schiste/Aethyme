//! Requests made when a session closes.

use super::*;

impl Broker {
    /// Persist a whole-checkout cleanup generation for an atomically queued
    /// terminal obligation. This is used after the close transaction and
    /// tries the GC lock itself, without waiting.
    ///
    /// A held GC lock is the expected case, not a failure: the background
    /// worker holds it for most of a run. The cleanup request is already
    /// committed in the close transaction's outbox, and whoever holds the
    /// lock is followed by an outbox reconcile that queues it (the running
    /// worker before its requested-cleanup lane, every broker open, every
    /// worker start), so nothing waits and nothing warns.
    pub(crate) fn request_checkout_cleanup_after_close(
        &mut self,
        session_id: i64,
    ) -> Result<PostCloseCleanupWake, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let _lock = match GcLock::acquire(&root) {
            Ok(lock) => lock,
            Err(BrokerOpError::GcLocked { pid }) => {
                crate::phase_telemetry::add("post_close_cleanup_wake_deferred", Duration::ZERO);
                return Ok(PostCloseCleanupWake::DeferredToHolder { pid });
            }
            Err(error) => return Err(error),
        };
        self.request_checkout_cleanup_after_close_under_gc_lock(session_id)?;
        Ok(PostCloseCleanupWake::Queued)
    }

    /// Under-lock half of [`Self::request_checkout_cleanup_after_close`].
    /// Callers already holding `GcLock` must use this method to avoid
    /// recursive lock acquisition.
    pub(crate) fn request_checkout_cleanup_after_close_under_gc_lock(
        &mut self,
        session_id: i64,
    ) -> Result<(), BrokerOpError> {
        let Some(request) = self.store().pending_checkout_cleanup_request(session_id)? else {
            return Ok(());
        };
        if request.completed_at_ms.is_some() {
            return Ok(());
        }
        let session = self.store().session(session_id)?;
        if session.origin != crate::SessionOrigin::Spawned
            || !session.status.is_closed()
            || session.cleanup_state != crate::SessionCleanupState::Closed
        {
            return Ok(());
        }
        let cleanup_allowed =
            crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| {
                policy.auto_remove && !policy.is_pinned(Path::new(&session.worktree_path))
            });
        if !cleanup_allowed {
            return Ok(());
        }
        self.queue_pending_checkout_cleanup_generation(request.not_before_ms)
    }

    pub(in super::super) fn queue_pending_checkout_cleanup_generation(
        &mut self,
        not_before_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let generation = if requested > completed {
            requested
        } else {
            now_ms()
                .max(requested.saturating_add(1))
                .max(completed.saturating_add(1))
                .max(1)
        };
        if generation != requested {
            self.artifact_sweep_meta_set(
                AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY,
                &generation.to_string(),
            )?;
        }
        let next_due = self
            .store()
            .next_pending_checkout_cleanup_at()?
            .unwrap_or(not_before_ms)
            .min(not_before_ms);
        // Routine outbox reconciliation must not clear a retained target's
        // cooldown merely because its original grace period has elapsed.
        let now = now_ms();
        let existing_retry = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|retry| *retry > now)
            .unwrap_or(0);
        let retry_after = if next_due > now {
            next_due.max(existing_retry)
        } else {
            existing_retry
        };
        self.artifact_sweep_meta_set(
            AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY,
            &if retry_after > now {
                retry_after.to_string()
            } else {
                String::new()
            },
        )?;
        Ok(())
    }

    /// Recover a crash between the session-close transaction and its worker
    /// wake-up. The outbox is small and indexed by due time; it does not scan
    /// session history.
    pub(in super::super) fn reconcile_checkout_cleanup_outbox(
        &mut self,
    ) -> Result<(), BrokerOpError> {
        let Some(next_due) = self.store().next_pending_checkout_cleanup_at()? else {
            return Ok(());
        };
        let root = self.main_root().to_path_buf();
        let Ok(_lock) = GcLock::acquire(&root) else {
            return Ok(());
        };
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok(());
        }
        self.queue_pending_checkout_cleanup_generation(next_due)
    }
}
