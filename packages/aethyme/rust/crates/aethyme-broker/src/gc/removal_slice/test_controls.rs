//! Test controls of the removal back-offs.

use super::*;

impl Broker {
    /// Test seam: end the steady removal back-off now, as if its wait had
    /// passed, keeping the idle streak.
    #[cfg(test)]
    pub(crate) fn end_steady_removal_back_off_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY, "")
            .unwrap();
    }

    /// Test seam: end a hard steady retry (a held lock, memory pressure,
    /// failures) now, as if its wait had passed.
    #[cfg(test)]
    pub(crate) fn end_steady_removal_hard_retry_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY, "")
            .unwrap();
    }

    /// Test seam: whether a hard steady retry is pending now.
    #[cfg(test)]
    pub(crate) fn steady_removal_hard_retry_pending_for_test(&mut self) -> bool {
        self.removal_retry_pending(
            ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
            now_ms(),
        )
        .unwrap()
    }

    /// Test seam: end the capacity pressure retry now, as if its wait had
    /// passed, keeping the out-of-time streak.
    #[cfg(test)]
    pub(crate) fn end_capacity_removal_back_off_for_test(&mut self) {
        self.artifact_sweep_meta_set(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, "")
            .unwrap();
    }
}
