//! What a cleanup plan says about each worktree.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupDisposition {
    Eligible,
    Dirty,
    PendingCommits,
    UnprovenProvenance,
    UnsafePath,
    InspectionFailed,
}

impl CleanupDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Dirty => "dirty",
            Self::PendingCommits => "pending_commits",
            Self::UnprovenProvenance => "unproven_provenance",
            Self::UnsafePath => "unsafe_path",
            Self::InspectionFailed => "inspection_failed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupRepresentation {
    Represented,
    Pending,
    Unproven,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupProvenance {
    pub representation: CleanupRepresentation,
    pub session_head: String,
    pub adopted_head: Option<String>,
    pub accepted_session_head: Option<String>,
    pub accepted_integration_commit: Option<String>,
    pub accepted_integration_tree: Option<String>,
    pub accepted_queue_entry_id: Option<i64>,
    pub accepted_queue_status: Option<MergeStatus>,
    pub represented_on: Option<String>,
    /// The commit that carried this head's work, when a recorded
    /// representation -- not ancestry -- is what proved it landed.
    pub represented_by_commit: Option<String>,
    pub pending_commit_count: u64,
}

/// What a recorded representation says about one session head.
pub(super) enum RecordedRepresentationEvidence {
    /// A named commit on a delivery target carried this head's work.
    Landed {
        representing: String,
        target: String,
    },
    /// The branch already held this head's net content, so no commit carried it.
    AlreadyHeld,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupWorktreePlan {
    pub session_id: i64,
    pub worktree_path: String,
    pub worktree_present: bool,
    pub branch_ref: String,
    pub branch_tip: Option<String>,
    pub delete_branch: bool,
    pub origin: SessionOrigin,
    pub disposition: CleanupDisposition,
    pub provenance: Option<CleanupProvenance>,
    pub estimated_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
    pub inspection_commands: Vec<String>,
    pub force_cleanup_command: String,
}

impl CleanupWorktreePlan {
    pub fn eligible(&self) -> bool {
        self.disposition == CleanupDisposition::Eligible
    }
}

pub const CLEANUP_PLAN_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupPlan {
    pub schema_version: u32,
    pub digest: String,
    pub retained_worktree_count: usize,
    pub eligible_worktree_count: usize,
    pub retained_branch_count: usize,
    pub eligible_branch_count: usize,
    /// Sum over worktrees whose size is known. A floor when
    /// `unmeasured_worktree_count` is non-zero -- read that before treating
    /// this as a total.
    pub estimated_retained_bytes: u64,
    pub estimated_reclaimable_bytes: u64,
    /// Retained worktrees nobody has ever walked. Always `0` after a
    /// [`SizeScan::Measure`](crate::SizeScan) pass, which measures everything
    /// it lists.
    pub unmeasured_worktree_count: usize,
    /// The oldest recorded measurement that went into the totals, so a reader
    /// can tell a fresh figure from one assembled out of stale records.
    pub sizes_measured_at_ms: Option<i64>,
    /// Every ref the plan judged provenance against, as `ref=commit`. Part of
    /// the digest, so a confirmation reviewed before any of them moved no
    /// longer matches after: a target that advanced can turn a retained
    /// worktree into an eligible one, and that is a different plan (#354).
    pub target_snapshot: Vec<String>,
    /// Absolute UTC cutoff and cursor bind a scoped plan to its reviewed batch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_before_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_session: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_limit: Option<u32>,
    /// Last selected session ID, even if a checkout disappears during inspection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_last_session: Option<i64>,
    pub worktrees: Vec<CleanupWorktreePlan>,
    /// Worktrees a recorded-size plan listed without judging eligibility,
    /// because the health-check budget ran out first (#460). Always `0` on a
    /// [`SizeScan::Measure`](crate::SizeScan) pass, which inspects everything,
    /// and left out of the JSON when `0` so a measured plan's digest is
    /// unchanged.
    #[serde(skip_serializing_if = "is_zero_count")]
    pub eligibility_not_inspected_count: usize,
}

fn is_zero_count(count: &usize) -> bool {
    *count == 0
}

/// How long a recorded-size cleanup plan spends judging eligibility before it
/// lists the remaining worktrees uninspected. `doctor`, `certify`, the verify
/// loop and `status --audit` take that path, and each eligibility check runs
/// git over the session's history, so on a repository with hundreds of
/// retained worktrees an unbounded pass ran for many minutes (#460).
pub const HEALTH_CHECK_ELIGIBILITY_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

impl Default for CleanupPlan {
    fn default() -> Self {
        Self {
            schema_version: CLEANUP_PLAN_SCHEMA_VERSION,
            digest: String::new(),
            retained_worktree_count: 0,
            eligible_worktree_count: 0,
            retained_branch_count: 0,
            eligible_branch_count: 0,
            estimated_retained_bytes: 0,
            estimated_reclaimable_bytes: 0,
            unmeasured_worktree_count: 0,
            sizes_measured_at_ms: None,
            target_snapshot: Vec::new(),
            closed_before_ms: None,
            after_session: None,
            batch_limit: None,
            batch_last_session: None,
            worktrees: Vec::new(),
            eligibility_not_inspected_count: 0,
        }
    }
}
