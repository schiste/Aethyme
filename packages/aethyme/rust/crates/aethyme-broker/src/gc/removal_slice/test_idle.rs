//! Test control of the idle streak.

use super::*;

impl Broker {
    /// Test seam: set the steady idle streak, as if that many idle steady
    /// slices had run.
    #[cfg(test)]
    pub(crate) fn set_steady_removal_idle_streak_for_test(&mut self, streak: u32) {
        self.artifact_sweep_meta_set(
            ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY,
            &streak.to_string(),
        )
        .unwrap();
    }
}
