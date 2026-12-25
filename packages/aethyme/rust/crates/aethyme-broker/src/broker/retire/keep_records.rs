//! A remembered keep and whether it still holds.

use super::*;

/// One remembered keep.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RetireKeep {
    /// HEAD and index modification time when it was kept.
    pub key: String,
    pub reason: String,
    pub at_ms: i64,
    pub attempts: u32,
    /// One of those attempts ran out of time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub out_of_time: bool,
    /// Why, in the words of the step that refused (a plan refusal, an
    /// archive or cleanup error), bounded; shown per session by
    /// `broker gc plan --json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// [`KEEP_DECISION_VERSION`] when it was kept; 0 for a record that
    /// predates the field.
    #[serde(default)]
    pub version: u32,
}

/// Whether a remembered keep still stands under the current decision. One
/// made by an older decision, or for a reason the decision no longer
/// produces ([`CodeClass::Obsolete`](super::retire_deadline::CodeClass)), is
/// not replayed.
pub(super) fn keep_is_current(keep: &RetireKeep) -> bool {
    use super::super::retire_deadline::{CodeClass, classify};
    keep.version >= KEEP_DECISION_VERSION && classify(&keep.reason) != CodeClass::Obsolete
}

/// Whether a keep records a report-only verdict: what enforcement would have
/// done, not a refusal. Once enforcement is on it is judged again at once.
pub(super) fn keep_is_report_only(keep: &RetireKeep) -> bool {
    matches!(keep.reason.as_str(), "would_force" | "would_remove_dirty")
}
