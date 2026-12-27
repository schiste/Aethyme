//! What an apply did and what health reports.

use super::*;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct GcApplyReport {
    pub digest: String,
    pub complete: bool,
    pub deadline_reached: bool,
    pub rows_removed: usize,
    pub files_completed: Vec<String>,
    /// Reviewed files retained instead of acted on, such as a gate log whose
    /// content changed after review. Each was dropped from the journal so it
    /// cannot pin the steps after it; none was deleted or rewritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files_skipped: Vec<GcSkippedFile>,
    pub sessions_cleaned: Vec<i64>,
    pub artifacts_reclaimed: Vec<String>,
    pub orphans_removed: Vec<String>,
    /// Gate cache entries removed, as paths.
    pub gate_caches_reclaimed: Vec<String>,
    /// Environment build cache entries evicted, as paths (#1275).
    pub environment_caches_reclaimed: Vec<String>,
    pub checkpoint_pins_released: Vec<i64>,
    pub publication_exposures_expired: Vec<i64>,
    /// Recovery archives removed, as paths.
    #[serde(default)]
    pub recovery_archives_removed: Vec<String>,
    pub reclaimed_bytes: u64,
    pub failures: Vec<String>,
    pub recovery_action: Option<String>,
}

/// One reviewed file an apply retained, and why.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct GcSkippedFile {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct GcHealth {
    /// Checks omitted by a bounded doctor health pass; counts are floors while
    /// this list is non-empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
    pub policy: RetentionPolicy,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention_config_warnings: Vec<RetentionConfigWarning>,
    pub pending_recovery_digest: Option<String>,
    pub candidate_rows: usize,
    pub candidate_files: usize,
    pub candidate_worktrees: usize,
    pub candidate_artifacts: usize,
    pub candidate_orphans: usize,
    pub estimated_reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_reclaimable_inodes: Option<u64>,
    pub estimated_retained_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_retained_inodes: Option<u64>,
    pub estimated_blocked_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_blocked_inodes: Option<u64>,
    pub over_retained_bytes_budget: bool,
    pub retained_bytes_deficit: u64,
    pub clears_retained_bytes_budget: bool,
    pub reclaim_order: crate::ReclaimOrder,
    /// What the byte totals can conclude about the budget. `doctor` reads
    /// recorded sizes, so this is where an unmeasured remainder surfaces.
    pub budget_verdict: crate::BudgetVerdict,
    /// Directories whose bytes are missing from the totals above. Counts
    /// orphaned worktree roots as well as retained worktrees, because an
    /// unsized orphan is exactly as absent from the total.
    pub unmeasured_directory_count: usize,
    /// Retained worktrees not searched for build directories within the
    /// health-check budget; `candidate_artifacts` is a floor when non-zero.
    pub artifact_worktrees_not_scanned: usize,
    pub sizes_measured_at_ms: Option<i64>,
    pub blockers: usize,
    /// Directories under a broker worktree root that no session claims.
    pub unclaimed_worktree_count: usize,
    pub unclaimed_worktree_bytes: u64,
    /// Closed sessions whose checkout is still on disk.
    pub closed_worktrees: ClosedWorktreeSummary,
}
