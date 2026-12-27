//! Recording the cursor and skipping empty serialized fields.

use super::*;

impl SessionRetirementSummary {
    pub(super) fn record_cursor(&mut self, cursor: &SessionRetirementCursor) {
        self.cursor = Some(SessionRetirementCursorPosition {
            after_session_id: cursor.after_session_id,
            high_water_session_id: cursor.high_water_session_id,
        });
    }
}

pub(super) fn is_zero_count(count: &usize) -> bool {
    *count == 0
}

pub(super) fn is_zero_ms(ms: &u64) -> bool {
    *ms == 0
}
