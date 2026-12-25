//! The session-retirement cursor and its entry point.

use super::*;

impl Broker {
    pub(super) fn session_retirement_cursor(
        &mut self,
    ) -> Result<(SessionRetirementCursor, Option<String>), BrokerOpError> {
        let raw = self.store().meta_get(SESSION_RETIREMENT_CURSOR_KEY)?;
        Ok((decode_session_retirement_cursor(raw.as_deref()), raw))
    }

    pub(super) fn persist_session_retirement_cursor(
        &mut self,
        cursor: &SessionRetirementCursor,
        expected_raw: &mut Option<String>,
    ) -> Result<bool, BrokerOpError> {
        let value = serde_json::to_string(cursor)
            .expect("serializing the session-retirement cursor is infallible");
        let changed = match self.store().meta_compare_and_set_for_session_retirement(
            SESSION_RETIREMENT_CURSOR_KEY,
            expected_raw.as_deref(),
            &value,
        ) {
            Ok(changed) => changed,
            Err(crate::BrokerError::SessionRetirementDatabaseBusy) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if !changed {
            return Err(BrokerOpError::AutoCleanupCursorChanged);
        }
        *expected_raw = Some(value);
        Ok(true)
    }

    /// Retire a bounded keyset page of sessions whose existing abandonment
    /// window has elapsed. This runs only in the mutating maintenance path;
    /// cleanup planning and read-only session snapshots remain unchanged.
    /// Each pass reports whether it moved the cursor
    /// (`retirement_cursor_advanced` or `retirement_cursor_unmoved`).
    pub(super) fn retire_abandoned_sessions(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<SessionRetirementSummary, BrokerOpError> {
        // Whether this pass could list processes is remembered per
        // repository, so `broker status` can say when no pass on the host
        // could judge holders (`sessions.process-table-denied`).
        crate::session_holder::take_last_process_table_observation();
        let summary = self.retire_abandoned_session_page(deadline)?;
        crate::stale_session_policy::record_process_table_observation(
            self.store(),
            crate::session_holder::take_last_process_table_observation(),
            now_ms(),
        );
        if let (Some(start), Some(end)) = (summary.cursor_start, summary.cursor) {
            crate::phase_telemetry::add(
                if start == end {
                    "retirement_cursor_unmoved"
                } else {
                    "retirement_cursor_advanced"
                },
                Duration::ZERO,
            );
        }
        Ok(summary)
    }
}
