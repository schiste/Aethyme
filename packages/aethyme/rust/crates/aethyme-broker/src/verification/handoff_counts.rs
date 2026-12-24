//! Counts and telemetry of a handoff.

use super::*;

impl<'a> PooledSlotHandoff<'a> {
    /// How many times the slot was given back and taken again.
    pub(crate) fn counts(&self) -> (u64, u64) {
        (self.releases.get(), self.reacquires.get())
    }

    /// Attach the counts to the command's metric line, when there are any.
    pub(crate) fn record_telemetry(&self) {
        let (releases, reacquires) = self.counts();
        if releases > 0 || reacquires > 0 {
            crate::phase_telemetry::attach(
                "verification_slot_handoff",
                serde_json::json!({"releases": releases, "reacquires": reacquires}),
            );
        }
    }
}
