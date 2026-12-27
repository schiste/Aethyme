//! Whether a removal is due.

use super::*;

impl Broker {
    /// Whether a worker checkout removal slice is due:
    /// [`Self::checkout_removal_trigger_due`] names a trigger.
    #[cfg(test)]
    pub(crate) fn capacity_removal_due(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        Ok(self.checkout_removal_trigger_due(now)?.is_some())
    }

    /// What makes a worker checkout removal slice due now, if anything.
    /// Automatic removal must be on. With the recorded linked-checkout count
    /// at three quarters of the limit configured now it is capacity
    /// pressure, once the last pressure slice's retry time has passed
    /// (unchanged). Otherwise it is the steady removal of landed checkouts
    /// when [`Self::steady_removal_due`] says so. Reads no checkout.
    pub(crate) fn checkout_removal_trigger_due(
        &mut self,
        now: i64,
    ) -> Result<Option<CheckoutRemovalTrigger>, BrokerOpError> {
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok(None);
        }
        if self.recorded_checkout_capacity_pressure_at_current_limit() {
            let pending =
                self.removal_retry_pending(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, now)?;
            return Ok((!pending).then_some(CheckoutRemovalTrigger::Pressure));
        }
        Ok(self
            .steady_removal_due(now)?
            .then_some(CheckoutRemovalTrigger::Steady))
    }

    /// Whether the steady removal of landed checkouts is due, from the
    /// database alone. A closed spawned session must still hold its
    /// checkout (with none, the worker is never woken for it), and no hard
    /// retry may be pending (memory pressure that outlasted the pacer,
    /// failed removals, a held lock, a worker that could not run the
    /// slice). Then it is due once its retry time passed (a minute after a
    /// removal, 5 to 30 minutes after slices that found nothing), or at once
    /// when a closed checkout's cleanup request became due since the last
    /// steady slice, so removal follows a landing within about a minute of
    /// its grace ending instead of waiting out the idle back-off.
    pub(crate) fn steady_removal_due(&mut self, now: i64) -> Result<bool, BrokerOpError> {
        if !self.store().closed_spawned_checkout_pending()?
            || self
                .removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, now)?
        {
            return Ok(false);
        }
        if !self.removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY, now)? {
            return Ok(true);
        }
        let last_run = self
            .artifact_sweep_meta_get(ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(self
            .store()
            .checkout_cleanup_became_due_between(last_run, now)?)
    }

    /// Whether a worker run may take another steady slice right after one
    /// that stopped with the lap unfinished: a closed spawned session still
    /// holds its checkout and no hard retry is pending. The steady retry
    /// the last slice set is not waited out; it paces broker opens, not a
    /// run that is still going.
    pub(in super::super) fn steady_removal_continuable(
        &mut self,
        now: i64,
    ) -> Result<bool, BrokerOpError> {
        Ok(self.store().closed_spawned_checkout_pending()?
            && !self
                .removal_retry_pending(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, now)?)
    }
}
