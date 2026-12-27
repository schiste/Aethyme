//! What `finish` reports.

use super::*;

/// Outcome class for `broker finish --session`: a human lifecycle helper
/// that only mutates state when the session is safe to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishStatus {
    Blocked,
    Closed,
    Cleaned,
    AlreadyClosed,
    AlreadyCleaned,
}

impl FinishStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Closed => "closed",
            Self::Cleaned => "cleaned",
            Self::AlreadyClosed => "already_closed",
            Self::AlreadyCleaned => "already_cleaned",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FinishOptions {
    pub keep_worktree: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishCleanupReport {
    pub requested: bool,
    pub kept: bool,
    pub attempted: bool,
    pub completed: bool,
    pub reclaimed_bytes: u64,
    /// Bytes of recognised build output removed from a worktree that finish
    /// kept. Separate from `reclaimed_bytes`, which counts worktree removal.
    #[serde(default)]
    pub artifact_bytes_reclaimed: u64,
    /// Post-close checkout reclaim could not be queued because another
    /// process (normally the background reclaim worker) holds the GC lock.
    /// The durable cleanup request is kept, so reclaim is deferred to that
    /// process or the next wake, not skipped. Omitted when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reclaim_deferred: bool,
    /// Process holding the GC lock when `reclaim_deferred` is set, when its
    /// lock file names one. Omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaim_worker_pid: Option<i64>,
    pub worktree_removed: bool,
    pub branch_removed: bool,
    pub branch_ref: Option<String>,
    pub branch_tip: Option<String>,
    pub failure: Option<String>,
    pub recovery_action: Option<String>,
    /// The ownership re-proof this cleanup needed because saved device
    /// numbers changed: the one that let an interrupted cleanup resume, or
    /// else the one `finish` made to record its recovery proof when the spawn
    /// witness predates a remount. `volume_uuid` (every recorded volume UUID
    /// still matched) or `device_renumber` (a record saved without UUIDs,
    /// re-proven through Git). Omitted for an exact match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership_reproof: Option<String>,
}

/// What a representation scan found for one session.
#[derive(Debug, serde::Serialize)]
pub struct RepresentationScan {
    pub session_id: i64,
    pub session_head: String,
    pub base: String,
    pub branch: String,
    pub branch_ref: String,
    pub branch_tip: String,
    /// Paths the session changed, in the order the content comparison uses.
    pub changed_paths: Vec<String>,
    pub search: crate::LandingSearch,
    /// A record already stored for this exact head, if any.
    pub existing: Option<crate::types::SessionRepresentation>,
    pub digest: String,
}

impl RepresentationScan {
    pub fn recorded(&self) -> bool {
        self.existing.is_some()
    }

    pub fn paths(&self) -> usize {
        self.changed_paths.len()
    }
}

/// Report from `broker finish --session`: close when safe, otherwise
/// explain exactly what must happen first.
#[derive(Debug, serde::Serialize)]
pub struct FinishReport {
    pub session_id: i64,
    pub worktree_path: String,
    pub status: FinishStatus,
    pub closed: bool,
    pub dirty_paths: Vec<String>,
    pub unsubmitted_commits: u64,
    pub latest_queue_entry_id: Option<i64>,
    pub latest_queue_status: Option<MergeStatus>,
    pub delivery: FinishDelivery,
    /// Set when this HEAD's work reached the default branch through a
    /// provider-side merge instead of through submit.
    pub representation: Option<SessionRepresentation>,
    pub pending_work: FinishPendingWork,
    pub leases_held: Vec<FinishLease>,
    pub last_gate: Option<FinishGateRun>,
    pub last_graph_integrity: Option<FinishGraphIntegrity>,
    /// Commits on HEAD that no remote holds. Present only when the repository
    /// opted into the push lane (`[delivery] push_session_branches`) and
    /// finish reached that check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpushed_commits: Option<u32>,
    pub cleanup_safe: bool,
    pub cleanup: FinishCleanupReport,
    pub recommended_next_action: Option<String>,
    pub summary: String,
    pub warnings: Vec<String>,
    pub next_commands: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishDelivery {
    pub submitted: bool,
    pub promoted: bool,
    pub published: bool,
    pub promotion_commit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishPendingWork {
    pub present: bool,
    pub dirty_path_count: usize,
    pub unsubmitted_commits: u64,
    pub worktree_missing: bool,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FinishLeaseState {
    Active,
    Released,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct FinishLease {
    pub path: String,
    pub kind: LeaseKind,
    pub state: FinishLeaseState,
    pub expires_at: Option<i64>,
    pub released_at: Option<i64>,
}
