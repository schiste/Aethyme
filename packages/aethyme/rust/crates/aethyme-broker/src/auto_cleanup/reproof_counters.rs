//! Counting ownership re-proofs.

use super::*;

impl OwnershipReproofLane {
    /// Count one accepted re-proof in this lane.
    pub(crate) fn record_reproved(self) {
        if let Some((reproved, ..)) = self.counters() {
            crate::phase_telemetry::add(reproved, Duration::ZERO);
        }
    }

    /// Count one refusal in this lane and under its reason's own counter.
    pub(crate) fn record_refused(self, reason: &str) {
        if let Some((_, refused, ..)) = self.counters() {
            crate::phase_telemetry::add(refused, Duration::ZERO);
            crate::phase_telemetry::add(ownership_reproof_refusal_counter(reason), Duration::ZERO);
        }
    }

    pub(super) fn record_unavailable(self) {
        if let Some((_, _, unavailable, _)) = self.counters() {
            crate::phase_telemetry::add(unavailable, Duration::ZERO);
        }
    }

    pub(super) fn record_registration(self, elapsed: Duration) {
        if let Some((.., registration)) = self.counters() {
            crate::phase_telemetry::add(registration, elapsed);
        }
    }
}
