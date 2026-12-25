//! The automatic cleanup pass.

use super::*;

impl Broker {
    /// The request and completed generation are read and updated while holding
    /// the same GC lock as the existing auto-cleanup plan/apply operation.
    /// No operator journal or cache request can enter this path.
    pub(in super::super) fn auto_checkout_cleanup_recovery_pass(
        &mut self,
        request_generation: i64,
        deadline: Instant,
    ) -> Result<Option<(crate::auto_cleanup::AutoCleanupReport, bool)>, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let Ok(_lock) = GcLock::acquire(&root) else {
            return Ok(None);
        };
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        if completed >= request_generation {
            return Ok(Some((
                crate::auto_cleanup::AutoCleanupReport::default(),
                true,
            )));
        }
        if requested != request_generation {
            // This pass was scheduled for a stale generation. Leave the
            // newer request and its completion marker untouched.
            return Ok(Some((
                crate::auto_cleanup::AutoCleanupReport::default(),
                false,
            )));
        }
        let report = self.auto_remove_disposable_checkouts_in_worker(Some(deadline))?;
        let removed_ids = report
            .removed
            .iter()
            .flat_map(|checkout| checkout.sessions.iter().copied())
            .collect::<Vec<_>>();
        if !removed_ids.is_empty() {
            self.store()
                .complete_checkout_cleanup_requests_after_removal(&removed_ids, now_ms())?;
        }
        let policy_valid = report.config_error.is_none();
        let no_deferred_work = report.deferred == 0;
        let mut generation_completed = false;
        if policy_valid && no_deferred_work {
            let latest_request = self
                .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            if latest_request == request_generation {
                self.artifact_sweep_meta_set(
                    AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                let now = now_ms();
                let retained_due = report.enabled
                    && self
                        .store()
                        .next_pending_checkout_cleanup_at()?
                        .is_some_and(|due| due <= now);
                let retry_after = if retained_due {
                    now.saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS)
                        .to_string()
                } else {
                    String::new()
                };
                self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, &retry_after)?;
                // Completing a scan generation grants no removal authority.
                // Retained per-session obligations remain pending and cooled.
                generation_completed = true;
            }
        }
        Ok(Some((report, generation_completed)))
    }
}
