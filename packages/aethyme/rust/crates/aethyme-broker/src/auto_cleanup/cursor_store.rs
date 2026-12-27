//! Reading and persisting the cleanup cursor.

use super::*;

impl Broker {
    pub(super) fn auto_cleanup_cursor(
        &mut self,
    ) -> Result<(AutoCleanupCursor, Option<String>), BrokerOpError> {
        let raw = self.store().meta_get(AUTO_CLEANUP_CURSOR_KEY)?;
        Ok((decode_auto_cleanup_cursor(raw.as_deref()), raw))
    }

    pub(super) fn persist_auto_cleanup_cursor(
        &mut self,
        cursor: &AutoCleanupCursor,
        expected_raw: &mut Option<String>,
    ) -> Result<(), BrokerOpError> {
        // This structure contains only integer fields, so JSON serialization
        // cannot fail. A storage write failure or stale checkpoint must stop
        // planning before any selected checkout can be applied.
        let value =
            serde_json::to_string(cursor).expect("serializing the cleanup cursor is infallible");
        if !self.store().meta_compare_and_set(
            AUTO_CLEANUP_CURSOR_KEY,
            expected_raw.as_deref(),
            &value,
        )? {
            return Err(BrokerOpError::AutoCleanupCursorChanged);
        }
        *expected_raw = Some(value);
        Ok(())
    }

    /// Capture every durable cursor that can advance during an automatic
    /// whole-checkout pass. A pass may discover inventory or move through
    /// checkout groups without deleting anything.
    pub(crate) fn auto_cleanup_progress_marker(
        &mut self,
    ) -> Result<AutoCleanupProgressMarker, BrokerOpError> {
        let cohort = self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?;
        let (group_cursor, _) = self.auto_cleanup_cursor()?;
        let (retirement_cursor, _) = self.session_retirement_cursor()?;
        Ok(AutoCleanupProgressMarker {
            cohort_generation: cohort.map_or(0, |state| state.generation),
            alias_refresh_generation: cohort.map_or(0, |state| state.alias_refresh_generation),
            alias_progress_sequence: cohort.map_or(0, |state| state.progress_sequence),
            group_cursor_generation: group_cursor.cohort_generation,
            group_cursor_after_session_id: group_cursor.after_session_id,
            group_cursor_high_water_session_id: group_cursor.high_water_session_id,
            retirement_cursor_after_session_id: retirement_cursor.after_session_id,
            retirement_cursor_high_water_session_id: retirement_cursor.high_water_session_id,
        })
    }
}
