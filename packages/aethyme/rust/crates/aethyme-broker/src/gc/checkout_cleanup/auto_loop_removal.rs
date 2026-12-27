//! The automatic cleanup loop and its deferrals.

use super::*;

impl Broker {
    pub(in super::super) fn run_auto_checkout_cleanup_recovery_worker_loop(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
        mut cleanup_pass: impl FnMut(
            &mut Self,
            i64,
            Option<Duration>,
        ) -> Result<
            Option<(crate::auto_cleanup::AutoCleanupReport, bool)>,
            BrokerOpError,
        >,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut no_progress_passes = 0usize;
        let mut removed_checkouts = 0usize;
        let mut seen_progress_markers = BTreeSet::new();
        loop {
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_time_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let pass_budget = remaining
                .map(|remaining| remaining.min(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET))
                .or(Some(AUTO_CHECKOUT_CLEANUP_WORKER_PASS_BUDGET));
            let progress_before = self.auto_cleanup_progress_marker()?;
            seen_progress_markers.insert(progress_before);
            let pass = match cleanup_pass(self, request_generation, pass_budget) {
                Ok(pass) => pass,
                Err(error) => {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_failed: {error}"
                    ))?;
                    return Ok(());
                }
            };
            let progress_after = self.auto_cleanup_progress_marker()?;
            let discovery_progressed =
                progress_after != progress_before && seen_progress_markers.insert(progress_after);
            let Some((report, generation_completed)) = pass else {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_lock_busy passes={passes}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
                continue;
            };
            removed_checkouts = removed_checkouts.saturating_add(report.removed.len());
            if max_duration.is_some_and(|limit| started_at.elapsed() >= limit) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_time_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if generation_completed {
                self.write_artifact_sweep_worker_status(&format!(
                    "checkout_cleanup_complete passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                self.defer_auto_checkout_cleanup_worker(&format!(
                    "checkout_cleanup_pass_limit passes={passes} removed={removed_checkouts}"
                ))?;
                return Ok(());
            }
            if report.removed.is_empty() && !discovery_progressed {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_auto_checkout_cleanup_worker(&format!(
                        "checkout_cleanup_no_progress passes={passes} removed={removed_checkouts}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
            } else {
                no_progress_passes = 0;
            }
        }
    }

    pub(in super::super) fn defer_auto_checkout_cleanup_worker(
        &mut self,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        self.defer_auto_checkout_cleanup_worker_for(reason, ARTIFACT_SWEEP_WORKER_RETRY_MS)
    }

    /// [`Self::defer_auto_checkout_cleanup_worker`] with its own retry.
    pub(in super::super) fn defer_auto_checkout_cleanup_worker_for(
        &mut self,
        reason: &str,
        retry_ms: i64,
    ) -> Result<(), BrokerOpError> {
        let retry_after = now_ms().saturating_add(retry_ms);
        self.artifact_sweep_meta_set(
            AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY,
            &retry_after.to_string(),
        )?;
        self.write_artifact_sweep_worker_status(reason)
    }
}
