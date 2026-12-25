//! What parking records and reports.

use super::*;

/// The explicit discard of a dirty park's unsaved work, allowed by
/// [`Broker::guard_dirty_parked_close`] and recorded only once the close or
/// cleanup that it allowed has succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirtyParkDiscard {
    pub(super) head: String,
    pub(super) reason: String,
}

/// What was recorded when a checkout was parked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ParkedCheckout {
    pub branch: String,
    /// The commit the checkout, the branch and the remote branch shared.
    pub head: String,
    /// The checkout's path, where a restore recreates it.
    pub path: String,
    pub parked_at_ms: i64,
    /// The envelope commit of the snapshot taken for the park, recorded only
    /// when the checkout held unsaved work (its snapshot held more than its
    /// HEAD, or that HEAD was not on the session branch): where that work is.
    /// `None` for a clean park, and for a record made before parks took a
    /// snapshot (clean by construction).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

/// What one park pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParkReport {
    pub examined: usize,
    pub parked: usize,
    /// Of `parked`, checkouts that held unsaved work.
    pub parked_dirty: usize,
    /// Checkouts holding unsaved work that report-only mode kept.
    pub would_park_dirty: usize,
    /// Sessions skipped: a lasting refusal still backing off.
    pub skipped_backoff: usize,
    /// Refusals by reason code.
    pub refused: BTreeMap<&'static str, usize>,
    /// Candidates were left for the next pass (cap or deadline).
    pub more_remaining: bool,
}
