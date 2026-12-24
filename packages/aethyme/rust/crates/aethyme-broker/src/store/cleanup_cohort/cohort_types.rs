//! Rows and outcomes of the cleanup cohort index.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupCohortScanState {
    pub(crate) revision: i64,
    pub(crate) generation: i64,
    /// Identifies the most recent complete filesystem alias refresh lap.
    /// Unlike `generation`, this advances without resetting the group cursor.
    pub(crate) alias_refresh_generation: i64,
    pub(crate) progress_sequence: i64,
    pub(crate) high_water_session_id: i64,
    pub(crate) after_session_id: i64,
    pub(crate) complete: bool,
    pub(crate) progress_at_ms: i64,
    pub(crate) unresolved_rows: i64,
    pub(crate) pending_dirty_rows: i64,
}

/// Pending session changes since the last complete discovery lap, read
/// without advancing the index. A caller that can prove none of them touches
/// its checkout may rely on the indexed rows for that checkout alone.
#[derive(Debug)]
pub(crate) struct CleanupCohortPendingDelta {
    /// The stored lap finished and its cursor reached its high-water mark.
    pub(crate) lap_complete: bool,
    pub(crate) unresolved_rows: i64,
    /// `None` when more rows are pending than the caller's cap.
    pub(crate) rows: Option<Vec<CleanupCohortPendingRow>>,
}

#[derive(Debug)]
pub(crate) struct CleanupCohortPendingRow {
    /// The session's current checkout path; `None` when the row was deleted.
    pub(crate) current_raw_path: Option<String>,
    /// What the index still says about this session, if it has a row.
    pub(crate) indexed: Option<(String, String, Option<String>)>,
}

#[derive(Debug)]
pub(crate) struct CleanupCohortScanPage {
    pub(crate) state: CleanupCohortScanState,
    pub(crate) sessions: Vec<Session>,
    pub(crate) dirty_sessions: Vec<CleanupCohortDirtySession>,
}

#[derive(Debug)]
pub(crate) struct CleanupCohortDirtySession {
    pub(crate) session_id: i64,
    pub(crate) revision: i64,
    pub(crate) session: Option<Session>,
}

#[derive(Debug)]
pub(crate) struct CleanupCohortDirtyResolvedRow {
    pub(crate) session_id: i64,
    pub(crate) revision: i64,
    pub(crate) row: Option<CleanupCohortResolvedRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupCohortResolvedRow {
    pub(crate) session_id: i64,
    pub(crate) raw_path: String,
    pub(crate) canonical_path: String,
    pub(crate) git_dir: Option<String>,
    pub(crate) resolution_error: Option<String>,
    pub(crate) cleanup_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupCohortIndexedRow {
    pub(crate) session_id: i64,
    pub(crate) raw_path: String,
    pub(crate) canonical_path: String,
    pub(crate) git_dir: Option<String>,
    pub(crate) resolution_error: Option<String>,
    pub(crate) cleanup_state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CleanupCohortPersistOutcome {
    Stored,
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CheckoutCleanupRequest {
    pub(crate) requested_at_ms: i64,
    pub(crate) not_before_ms: i64,
    pub(crate) completed_at_ms: Option<i64>,
    pub(crate) compact_requested_at_ms: Option<i64>,
    pub(crate) compact_retry_after_ms: Option<i64>,
    pub(crate) compact_completed_at_ms: Option<i64>,
}
