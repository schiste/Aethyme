//! The sandboxed stand-down marks and the keep report.

use super::*;

impl Broker {
    /// This process is sandboxed and so stands down from work that needs the
    /// repository's Git directory: counted and noted for `broker status`.
    pub(in super::super) fn note_sandboxed_stand_down(&self) {
        crate::phase_telemetry::add(
            "checkout_retirement_sandboxed_skip",
            std::time::Duration::ZERO,
        );
        crate::warn_unrecorded(
            "record the sandboxed retirement stand-down",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_SANDBOXED_KEY,
                &crate::clock::epoch_ms().to_string(),
            ),
        );
    }

    /// When a lap that was not sandboxed last ran, to ten minutes.
    pub(crate) fn checkout_retirement_unsandboxed_lap_ms(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok())
            .filter(|at_ms: &i64| *at_ms > 0)
    }

    /// When a pass last stood down as sandboxed and no unsandboxed pass has
    /// run since.
    pub(crate) fn checkout_retirement_sandboxed_at_ms(&self) -> Option<i64> {
        self.store_ref()
            .meta_get(CHECKOUT_RETIREMENT_SANDBOXED_KEY)
            .ok()
            .flatten()
            .and_then(|value| value.parse().ok())
            .filter(|at_ms: &i64| *at_ms > 0)
    }

    /// The remembered keeps as `broker gc plan --json` shows them.
    pub(crate) fn checkout_retirement_keep_report(
        &self,
    ) -> Vec<crate::retention::GcRetirementKeep> {
        self.checkout_retirement_keeps()
            .into_iter()
            .map(|(session_id, keep)| crate::retention::GcRetirementKeep {
                session_id,
                reason: keep.reason,
                detail: keep.detail,
                kept_at_ms: keep.at_ms,
                attempts: keep.attempts,
            })
            .collect()
    }
}
