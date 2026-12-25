//! The plan, its outcome and why entries are kept.

use super::*;

/// A reviewed reclamation plan.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReclaimPlan {
    pub digest: String,
    pub root: PathBuf,
    /// The one worktree a session-scoped plan covers; absent for the root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<PathBuf>,
    pub candidates: Vec<ReclaimCandidate>,
    pub reclaimable_bytes: u64,
    pub total_bytes: u64,
}

/// What an apply actually removed.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReclaimOutcome {
    pub removed: Vec<PathBuf>,
    pub reclaimed_bytes: u64,
    pub skipped: Vec<String>,
    /// Reclaimable now, but not in the reviewed plan, so left in place. A
    /// later plan includes them.
    pub not_reviewed: Vec<PathBuf>,
}

/// A fixed label for why a candidate is kept, for command metrics. Reasons
/// are free text that can name paths and processes, which must never reach a
/// metrics row; the label says which protection kept it.
pub fn kept_reason_class(reason: &str) -> &'static str {
    if reason.starts_with("session is still active") {
        "active_session"
    } else if reason == UNRECORDED_WORKTREE_REASON {
        "unrecorded_worktree"
    } else if reason == NOT_REVIEWED_REASON {
        "not_reviewed"
    } else if reason.starts_with("Git index changed")
        || reason.starts_with("cannot read when this worktree's Git index")
    {
        "recent_work"
    } else if reason.starts_with("process ") {
        "open_file_use"
    } else {
        "other"
    }
}

pub(super) const UNRECORDED_WORKTREE_REASON: &str =
    "no session of this repository records this worktree";

pub(super) const NOT_REVIEWED_REASON: &str = "not in the reviewed plan";
