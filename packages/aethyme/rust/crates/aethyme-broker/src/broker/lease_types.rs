//! Lease claims, holders and planned overlaps.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct LeaseBlocker {
    pub session_id: i64,
    pub path: String,
    pub kind: LeaseKind,
    /// Holder's session status, so the reader can tell a live editor from a
    /// stale holder. A lease never refuses; it informs.
    pub holder_status: Option<String>,
    /// Repository, Chau7 tab, and AI provider when the holder supplied them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder_context: Option<String>,
    /// For the submit audit: whether the two sessions' edits conflict
    /// (`high`) or merge cleanly (`low`). Absent where it was not assessed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<String>,
    /// Why this lease is worth knowing about.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What the holder changed in the overlapping files, on the row reporting
    /// them. Absent when the repository turned this off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_changes: Option<crate::overlap_diff::OverlapChanges>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LeaseClaimReport {
    pub session_id: i64,
    pub path: String,
    /// Always true and `blockers` always empty: a lease never refuses a
    /// claim. Both are kept so the JSON shape of `leases claim` stays stable.
    pub accepted: bool,
    pub blockers: Vec<LeaseBlocker>,
    /// Other live sessions' leases on the claimed path, each with the reason
    /// and how to coordinate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<LeaseBlocker>,
}

/// The live holders of other sessions' leases, for a lease claim, a submit
/// audit, a guarded exec and the leases a new session plans. Another
/// session's lease never refuses any of them: every session delivers through
/// its own pull request, so an overlapping lease informs, with how to
/// coordinate.
pub(crate) struct LeaseHolders {
    /// Derived status of each live session (active or idle).
    pub(super) live: std::collections::HashMap<i64, SessionStatus>,
}

impl LeaseHolders {
    pub(crate) fn new(live: std::collections::HashMap<i64, SessionStatus>) -> Self {
        Self { live }
    }

    /// The derived status of a live holder; `None` once it is not live.
    pub(crate) fn status_of(&self, session_id: i64) -> Option<SessionStatus> {
        self.live.get(&session_id).copied()
    }

    pub(crate) fn is_live(&self, session_id: i64) -> bool {
        self.live.contains_key(&session_id)
    }

    /// Why an overlapping lease is still worth knowing about.
    pub(crate) fn overlap_reason(&self, session_id: i64, blocker: &LeaseBlocker) -> String {
        if !self.is_live(blocker.session_id) {
            return format!(
                "held by a session that is not live ({}); its leases never block",
                blocker.holder_status.as_deref().unwrap_or("unknown")
            );
        }
        format!(
            "this repository delivers through pull requests (verify-only), so a lease \
             informs rather than blocks; coordinate: aethyme broker advanced note send \
             --session {session_id} --to-session {} --message \"…\"",
            blocker.session_id
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseOverlapRelation {
    Exact,
    Directory,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeasePlanOverlap {
    pub relation: LeaseOverlapRelation,
    pub session_id: i64,
    pub path: String,
    pub kind: LeaseKind,
    /// Unix epoch milliseconds; `None` means the lease does not expire.
    pub expires_at: Option<i64>,
    pub owner_status: SessionStatus,
    pub owner_worktree: String,
    pub owner_activity_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_pid_alive: Option<bool>,
    /// Repository, Chau7 tab, and AI provider when the owner supplied them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_context: Option<String>,
    /// Lease liveness bound to the holder process (#360).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liveness: Option<crate::lease_liveness::LeaseLiveness>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liveness_evidence: Option<crate::lease_liveness::LeaseLivenessEvidence>,
    pub safe_next_actions: Vec<String>,
    /// What the holder changed in the requested path, for `leases plan`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_changes: Option<crate::overlap_diff::OverlapChanges>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeasePathPlan {
    pub path: String,
    pub owned: Vec<LeasePlanOverlap>,
    /// Every other session's lease on this path. None refuses a claim.
    pub conflicts: Vec<LeasePlanOverlap>,
    /// Always false: a lease never refuses a claim. Kept so the JSON shape of
    /// `leases plan` stays stable.
    pub would_conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LeasePlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<i64>,
    pub paths: Vec<LeasePathPlan>,
    /// Always false; see [`LeasePathPlan::would_conflict`].
    pub would_conflict: bool,
}
