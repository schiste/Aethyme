//! The row expiry lane of the broker.

use super::*;

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}

impl crate::Broker {
    /// One bounded pass of the aged gate row lane. Cheap when not due: one
    /// meta read; when due but nothing is aged, one selection query.
    pub(crate) fn run_gate_row_expiry_lane(&mut self) -> Option<GateRowPass> {
        self.run_gate_row_expiry_lane_with(Limits::DEFAULT, None)
    }

    /// `now_ms` overrides the clock for the age cutoff (tests only).
    pub(crate) fn run_gate_row_expiry_lane_with(
        &mut self,
        limits: Limits,
        now_override_ms: Option<i64>,
    ) -> Option<GateRowPass> {
        let now_ms = now_override_ms.unwrap_or_else(crate::clock::epoch_ms);
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, crate::clock::epoch_ms()) {
            crate::phase_telemetry::add("gate_row_expiry_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("gate_row_expiry");
        let mut pass = GateRowPass::default();
        let deadline = Instant::now() + limits.budget;
        self.expire_gate_rows(&mut pass, limits, now_ms, deadline);
        for (name, count) in [
            ("gate_row_expiry_policy_unreadable", pass.policy_unreadable),
            ("gate_row_expiry_rows_unreadable", pass.rows_unreadable),
            ("gate_row_expiry_dir_unresolved", pass.dir_unresolved),
            ("gate_row_expiry_delete_failed", pass.delete_failed),
            ("gate_row_expiry_unlink_failed", pass.unlink_failed),
            ("gate_row_expiry_dir_changed", pass.dir_changed),
            ("gate_row_expiry_paced_stop", pass.paced_stop),
            ("gate_row_expiry_kept_unsafe_log", pass.kept_unsafe_log),
            (
                "gate_row_expiry_kept_log_recently_modified",
                pass.kept_log_recently_modified,
            ),
        ] {
            for _ in 0..count.min(1_000) {
                crate::phase_telemetry::add(name, Duration::ZERO);
            }
        }
        crate::phase_telemetry::attach(
            "gate_row_expiry",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if pass.cursor_to != pass.cursor_from {
            crate::warn_unrecorded(
                "record the gate row expiry cursor",
                self.store_ref()
                    .meta_set(CURSOR_KEY, &pass.cursor_to.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        let unreadable = pass.policy_unreadable + pass.rows_unreadable + pass.dir_unresolved > 0;
        if !pass.capped && !unreadable {
            crate::warn_unrecorded(
                "record the gate row expiry pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &crate::clock::epoch_ms().to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(pass)
    }
}
