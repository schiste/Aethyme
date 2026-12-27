//! Cleanup sweep reports and retention.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupSweepFailure {
    pub session_id: i64,
    pub reason: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupSweepReport {
    pub applied: bool,
    pub plan: CleanupPlan,
    pub removed_session_ids: Vec<i64>,
    pub failures: Vec<CleanupSweepFailure>,
    /// Recognised build output removed from closed checkouts that apply kept.
    pub artifact_directories_reclaimed: usize,
    pub artifact_bytes_reclaimed: u64,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RetentionConfigStatus {
    pub warnings: Vec<crate::RetentionConfigWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RetentionConfigStatus {
    pub(super) fn is_healthy(&self) -> bool {
        self.warnings.is_empty() && self.error.is_none()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupRetention {
    pub inventory_complete: bool,
    pub inventory_deferred_sessions: usize,
    /// The interactive budget ran out before the gate-volume probe could
    /// establish which volume has the least free space.
    #[serde(skip)]
    pub gate_headroom_deferred: bool,
    /// False on routine status: eligibility requires an explicit audit.
    pub eligibility_checked: bool,
    pub broker_owned_worktree_count: usize,
    pub retained_session_branch_count: usize,
    pub eligible_worktree_count: usize,
    pub estimated_retained_bytes: u64,
    pub estimated_reclaimable_bytes: u64,
    pub estimated_blocked_bytes: u64,
    pub retained_bytes_budget: u64,
    pub over_retained_bytes_budget: bool,
    /// Bytes above the budget. `0` within budget or with no budget set.
    pub retained_bytes_deficit: u64,
    /// Whether removing everything currently eligible would get back under
    /// budget. `false` alongside a deficit is the shape #176 was reported in:
    /// megabytes reclaimable against gigabytes retained. That is not a backlog
    /// somebody can work off, so it must not be advised as one.
    pub clears_retained_bytes_budget: bool,
    /// What the byte totals above are actually able to conclude about the
    /// budget. Status reads recorded sizes rather than walking the disk, so
    /// its total is a floor, and a floor answers "over budget" but not "within
    /// budget" -- the bytes it skipped are exactly the ones that would decide
    /// (#176).
    pub budget_verdict: crate::BudgetVerdict,
    /// Retained worktrees whose size nobody has measured yet.
    pub unmeasured_worktree_count: usize,
    /// The oldest measurement behind these totals.
    pub sizes_measured_at_ms: Option<i64>,
    pub oldest_closed_age_days: u64,
    pub closed_worktrees_policy_days: u32,
    /// Free bytes on the volume this repository's gates run on, read once.
    ///
    /// The retained-bytes budget above is per repository and the volume is
    /// shared, so this is the only reading on `CleanupRetention` that can say
    /// whether work can actually run here. It is measured here rather than at
    /// the advice site so that `severity` and the evidence line reporting
    /// "host free space" are two renderings of one reading and cannot
    /// disagree — which is the failure the escalation below exists to remove.
    ///
    /// It is the volume gates refuse on, not the repository's: see
    /// [`Broker::gate_headroom`].
    pub host_available_bytes: Option<u64>,
    /// The directory [`Self::host_available_bytes`] was read at, so an
    /// operator can tell which volume is short.
    pub host_volume_probe: Option<PathBuf>,
    /// The directory the free-inode count was read at.
    pub host_inode_volume_probe: Option<PathBuf>,
    /// Free inodes on the most constrained broker gate volume.
    pub inodes_free: Option<u64>,
    /// Sum of recorded inode counts for broker-owned worktrees. A floor when
    /// worktree_inode_unmeasured is non-zero; status never walks these trees.
    /// A closed worktree is measured by the cleanup plan's size warmer; a live
    /// one only by `gc storage plan`'s warmer, one directory per run, so live
    /// sessions count as unmeasured until a storage plan has reached them.
    pub worktree_inodes: u64,
    pub worktree_inode_unmeasured: usize,
    pub severity: StatusAdviceSeverity,
    /// Config warnings/errors are carried with the retention picture so
    /// status can explain a bad file without failing before it can report it.
    #[serde(skip_serializing_if = "RetentionConfigStatus::is_healthy")]
    pub retention_config: RetentionConfigStatus,
    /// One bounded, namespace-scoped snapshot of the last artifact sweep.
    /// This is read from broker metadata; status does not scan the filesystem.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_artifact_sweep: Option<crate::ArtifactSweepLastReport>,
    /// A malformed or unreadable saved report is described here without
    /// failing the rest of status or hiding the rest of its evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_artifact_sweep_error: Option<String>,
    /// Directories under a broker worktree root that no session row claims
    /// (#176). Unsized on this path -- status runs often, and the count is
    /// the signal; `gc plan` measures the bytes.
    pub reconciliation: WorktreeReconciliation,
    /// Closed sessions whose checkout is still on disk -- what a state-only
    /// `finish close` leaves behind -- with recorded bytes and the command
    /// that shows which of them GC would reclaim.
    pub closed_worktrees: crate::retention::ClosedWorktreeSummary,
}
