//! Holding removal back.

use super::*;

impl Broker {
    /// Keep the worker from being woken again for steady removal for
    /// `wait_ms`: a run that was due for it exited before its slice (the
    /// host deleter slot was busy, the runtime could not be verified, the
    /// worker could not start, or no time was left for a slice).
    pub(crate) fn defer_steady_removal(&mut self, wait_ms: i64) -> Result<(), BrokerOpError> {
        crate::phase_telemetry::add("artifact_worker_steady_removal_deferred", Duration::ZERO);
        self.artifact_sweep_meta_set(
            ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
            &now_ms().saturating_add(wait_ms).to_string(),
        )
    }

    /// Put the heavy lanes due in this run off until the post-boot hold
    /// ends, `remaining` from now: each keeps its request and gets a retry
    /// time, exactly as a lane deferred for a busy lock does. Nothing is
    /// removed, skipped or completed.
    pub(in super::super) fn hold_heavy_artifact_worker_lanes_after_boot(
        &mut self,
        remaining: Duration,
        removal_trigger: Option<CheckoutRemovalTrigger>,
        compact_due: bool,
        checkout_cleanup_due: bool,
    ) -> Result<(), BrokerOpError> {
        crate::phase_telemetry::add("artifact_worker_post_boot_hold", remaining);
        let wait_ms = i64::try_from(remaining.as_millis())
            .unwrap_or(i64::MAX)
            .max(1);
        match removal_trigger {
            Some(CheckoutRemovalTrigger::Steady) => self.defer_steady_removal(wait_ms)?,
            Some(CheckoutRemovalTrigger::Pressure) => self.artifact_sweep_meta_set(
                ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY,
                &now_ms().saturating_add(wait_ms).to_string(),
            )?,
            None => {}
        }
        if compact_due {
            self.defer_auto_compact_checkout_worker("compact_checkout_post_boot_hold", wait_ms)?;
        }
        if checkout_cleanup_due {
            self.defer_auto_checkout_cleanup_worker_for(
                "checkout_cleanup_post_boot_hold",
                wait_ms,
            )?;
        }
        self.write_artifact_sweep_worker_status(&format!("post_boot_hold remaining_ms={wait_ms}"))
    }

    /// Whether the retry time stored under `key` is still ahead of `now`.
    pub(in super::super) fn removal_retry_pending(
        &mut self,
        key: &str,
        now: i64,
    ) -> Result<bool, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(key)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|retry_after| retry_after > now))
    }
}
