//! Where the cleanup and retirement passes resume.

use super::*;

/// Durable scheduling state for closed-checkout cleanup. It grants no
/// authority to remove a checkout; every candidate still passes the regular
/// ownership, lifecycle, cleanliness and process-use proofs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct AutoCleanupCursor {
    pub(super) version: u32,
    pub(super) cohort_generation: i64,
    pub(super) after_session_id: i64,
    pub(super) high_water_session_id: i64,
}

/// Durable progress observed by the whole-checkout recovery worker. The path
/// inventory, checkout-group planner and abandoned-session pass each advance
/// a separate cursor, so removal count alone is not a complete progress test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct AutoCleanupProgressMarker {
    pub(super) cohort_generation: i64,
    pub(super) alias_refresh_generation: i64,
    pub(super) alias_progress_sequence: i64,
    pub(super) group_cursor_generation: i64,
    pub(super) group_cursor_after_session_id: i64,
    pub(super) group_cursor_high_water_session_id: i64,
    pub(super) retirement_cursor_after_session_id: i64,
    pub(super) retirement_cursor_high_water_session_id: i64,
}

impl Default for AutoCleanupCursor {
    fn default() -> Self {
        Self {
            version: AUTO_CLEANUP_CURSOR_VERSION,
            cohort_generation: 0,
            after_session_id: 0,
            high_water_session_id: 0,
        }
    }
}

pub(super) fn decode_auto_cleanup_cursor(value: Option<&str>) -> AutoCleanupCursor {
    value
        .and_then(|value| serde_json::from_str::<AutoCleanupCursor>(value).ok())
        .filter(|cursor| {
            cursor.version == AUTO_CLEANUP_CURSOR_VERSION
                && cursor.cohort_generation >= 0
                && cursor.after_session_id >= 0
                && cursor.high_water_session_id >= cursor.after_session_id
        })
        .unwrap_or_default()
}

/// Durable progress for the bounded open-session retirement lane. It never
/// authorizes closure: each row is reloaded and judged against the current
/// activity and holder evidence before the state transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct SessionRetirementCursor {
    pub(super) version: u32,
    pub(super) after_session_id: i64,
    pub(super) high_water_session_id: i64,
}

impl Default for SessionRetirementCursor {
    fn default() -> Self {
        Self {
            version: SESSION_RETIREMENT_CURSOR_VERSION,
            after_session_id: 0,
            high_water_session_id: 0,
        }
    }
}

pub(super) fn decode_session_retirement_cursor(value: Option<&str>) -> SessionRetirementCursor {
    value
        .and_then(|value| serde_json::from_str::<SessionRetirementCursor>(value).ok())
        .filter(|cursor| {
            cursor.version == SESSION_RETIREMENT_CURSOR_VERSION
                && cursor.after_session_id >= 0
                && cursor.high_water_session_id >= cursor.after_session_id
        })
        .unwrap_or_default()
}
