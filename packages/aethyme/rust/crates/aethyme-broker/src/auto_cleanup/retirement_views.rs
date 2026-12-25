//! Cursor positions and retirement views shown to readers.

use super::*;

/// Where the closed-checkout planner stands, for the capacity slice: whether
/// the path index is complete, the groups left in the current lap, and the
/// planner cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapacityRemovalLapPosition {
    pub index_complete: bool,
    pub lap_remaining: usize,
    pub after_session_id: i64,
    pub high_water_session_id: i64,
    /// How far the checkout path index lap has got, as the last session id
    /// it indexed and the session id it runs to.
    pub index_after_session_id: i64,
    pub index_high_water_session_id: i64,
}

/// The retirement cursor as reported: the last session judged in the current
/// lap and the highest open session id the lap covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionRetirementCursorPosition {
    pub after_session_id: i64,
    pub high_water_session_id: i64,
}

/// The landed-session retirement counts `broker status` shows, taken from the
/// last automatic-maintenance report. Present only once the landed lane has
/// judged at least one session.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LandedSessionRetirementView {
    pub evaluated_at_ms: i64,
    pub examined: usize,
    pub closed: usize,
    /// Of `examined` and `closed`, the sessions judged in the merged-pull-
    /// request window (`session_merged_after_hours`).
    #[serde(skip_serializing_if = "is_zero_count")]
    pub merged_pull_request_examined: usize,
    #[serde(skip_serializing_if = "is_zero_count")]
    pub merged_pull_request_closed: usize,
    /// Sessions closed per lane reason (`merged_pull_request_landed`,
    /// `landed`, `abandoned`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub closed_by_reason: std::collections::BTreeMap<String, usize>,
    /// Sessions past the abandonment window asked that window first.
    #[serde(skip_serializing_if = "is_zero_count")]
    pub abandonment_examined: usize,
    /// What the abandonment window did with them: closed, and kept per
    /// reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abandonment: Option<AbandonmentRetirementView>,
    /// Sessions closed per holder evidence (`gone`, `moved_on`,
    /// `lease_expired`, `unbound`).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub closed_by_holder_evidence: std::collections::BTreeMap<String, usize>,
    /// Kept sessions per reason; the reasons are `LandedSessionDecline` codes.
    pub declined: std::collections::BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<SessionRetirementCursorPosition>,
    /// Where the cursor stood when the reported passes began; equal to
    /// `cursor` when the lap did not move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor_start: Option<SessionRetirementCursorPosition>,
}

/// What the abandonment window (`session_abandoned_after_hours`) did with the
/// sessions past it: how many it judged and closed, and why it kept the rest.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AbandonmentRetirementView {
    pub examined: usize,
    pub closed: usize,
    /// Kept sessions per `AbandonmentKeepReason` code (`lease_held`,
    /// `holder_alive_current`, `open_files_in_checkout`, ...).
    pub kept: std::collections::BTreeMap<String, usize>,
}
