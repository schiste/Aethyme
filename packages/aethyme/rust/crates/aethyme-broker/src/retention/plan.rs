//! The reviewed plan.

use super::*;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct GcPlan {
    pub schema_version: u32,
    pub digest: String,
    /// Checks omitted by a bounded health pass. Such a plan is a report only
    /// and cannot describe an empty or complete candidate set.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_checks: Vec<String>,
    pub evaluated_at: i64,
    /// UTC-day floor used for retention-age decisions in schema 4 plans.
    /// Exact evaluation time remains separate for reporting and live checks.
    /// Missing on older plans and journals, which retain their exact-time rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age_anchor_ms: Option<i64>,
    pub policy: RetentionPolicy,
    /// Unknown fields are ignored for forward compatibility, but remain in
    /// the plan so the operator sees exactly what this binary did not apply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retention_config_warnings: Vec<RetentionConfigWarning>,
    pub rows: Vec<GcRowCandidate>,
    pub files: Vec<GcFileCandidate>,
    pub worktrees: Vec<GcWorktreeCandidate>,
    pub artifacts: Vec<GcArtifactCandidate>,
    pub orphans: Vec<GcOrphanCandidate>,
    /// Entries of this repository's managed gate cache a reviewed `gc apply`
    /// may remove, least recently used first (#295).
    #[serde(default)]
    pub gate_caches: Vec<GcGateCacheCandidate>,
    /// Unused entries of the host environment build cache that belong to
    /// this repository, least recently used first (#1275).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_caches: Vec<GcEnvironmentCacheCandidate>,
    pub blockers: Vec<GcBlocker>,
    /// Recovery archives a reviewed `gc apply` may remove. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_archives: Vec<GcRecoveryArchiveCandidate>,
    /// Closed-session checkpoint pins that a reviewed `gc apply` may release.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkpoint_pin_releases: Vec<GcCheckpointPinRelease>,
    /// Publication exposures past policy age that a reviewed `gc apply` may
    /// move to the terminal `expired` state.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub publication_exposure_expiries: Vec<GcPublicationExposureExpiry>,
    /// Protection counts and byte estimates grouped by blocker kind. This is
    /// reporting only and intentionally excluded from the authorization
    /// digest, like the other measured byte totals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocker_summary: Vec<GcBlockerSummary>,
    /// Retained worktree bytes grouped by the blocker that holds them. This
    /// is reporting only and intentionally excluded from the authorization
    /// digest, like the other measured byte totals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_blocker_summary: Vec<GcWorktreeBlockerSummary>,
    /// Large ignored directories outside the safe artifact catalog. These
    /// are reporting-only and excluded from the authorization digest.
    #[serde(default)]
    pub declined_artifacts: Vec<GcDeclinedArtifact>,
    pub estimated_reclaimable_bytes: u64,
    /// Known inode count the plan proposes to reclaim. None means at least one
    /// candidate has not been measured for inodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_reclaimable_inodes: Option<u64>,
    /// Every byte held by retained worktrees, whether or not this plan acts on
    /// it. Reporting only: excluded from the digest so measured sizes never
    /// invalidate an authorization.
    pub estimated_retained_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_retained_inodes: Option<u64>,
    /// Bytes this plan deliberately leaves in place because a retention or
    /// provenance gate blocked them.
    pub estimated_blocked_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_blocked_inodes: Option<u64>,
    /// Bytes in [`GcPlan::declined_artifacts`]. Kept separate from
    /// `estimated_reclaimable_bytes` so evidence can never be mistaken for a
    /// deletion authorization.
    #[serde(default)]
    pub estimated_declined_artifact_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_declined_artifact_inodes: Option<u64>,
    /// This repository's gate cache, held entries included. `None` when the
    /// per-user cache directory cannot be resolved at all.
    #[serde(default)]
    pub gate_cache: Option<GcGateCacheInventory>,
    /// This repository's part of the host environment cache. `None` when it
    /// has none, or the host state directory cannot be resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_cache: Option<GcEnvironmentCacheInventory>,
    /// Regenerable build output this plan would remove: build caches in
    /// finished sessions' worktrees plus gate cache candidates. Already part
    /// of `estimated_reclaimable_bytes`; broken out because it is the figure a
    /// gate refusing for disk headroom needs (#295).
    #[serde(default)]
    pub estimated_build_output_reclaimable_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_build_output_reclaimable_inodes: Option<u64>,
    /// Directories under a broker worktree root that no session row claims
    /// (#176). Reporting only, and excluded from the digest for the same
    /// reason the byte totals are: this plan does not act on these, so a
    /// directory appearing or vanishing must not invalidate an operator's
    /// authorization to remove something else.
    ///
    /// Which rule the candidate lists above are ordered by, and therefore
    /// what a time-bounded `gc apply` will reach before its deadline.
    #[serde(default = "default_reclaim_order")]
    pub reclaim_order: crate::ReclaimOrder,
    /// Bytes above `retained_bytes_budget`. `0` within budget or unset.
    /// Reporting only: excluded from the digest with the other totals.
    #[serde(default)]
    pub retained_bytes_deficit: u64,
    /// Whether applying all of this plan would bring retention under budget.
    /// `false` with a non-zero deficit is a budget no reclamation can satisfy,
    /// which is a different problem from a backlog and reads differently.
    #[serde(default = "default_clears_budget")]
    pub clears_retained_bytes_budget: bool,
    /// What the byte totals are actually able to conclude about the budget.
    /// A plan assembled without walking the trees reports floors, and a floor
    /// answers "over budget" but never "within budget" (#176).
    #[serde(default = "default_budget_verdict")]
    pub budget_verdict: crate::BudgetVerdict,
    /// Directories whose bytes are missing from the totals above because
    /// nobody walked them -- retained worktrees and orphaned worktree roots
    /// alike. `0` on the full audit, which measures everything it lists.
    #[serde(default)]
    pub unmeasured_directory_count: usize,
    /// The oldest recorded measurement behind the byte totals.
    #[serde(default)]
    pub sizes_measured_at_ms: Option<i64>,
    /// Retained worktrees a recorded-size plan did not search for build
    /// directories because its scan budget ran out (#460), so `artifacts` is
    /// a floor. Always `0` on the full audit, and left out of the JSON when
    /// `0` so a measured plan's digest is unchanged.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub artifact_worktrees_not_scanned: usize,
    /// `None` only when re-reading a plan written before the sweep existed.
    /// That is deliberately not the same value as a sweep that found nothing:
    /// a plan that never looked must not read as a plan that looked and found
    /// a clean root.
    #[serde(default)]
    pub reconciliation: Option<crate::WorktreeReconciliation>,
    /// Closed sessions whose checkout is still on disk, whether or not GC
    /// proposes them. Reporting only; not part of the digest.
    #[serde(default)]
    pub closed_worktrees: ClosedWorktreeSummary,
    /// This repository's recovery archives. `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_archive_inventory: Option<RecoveryArchiveInventory>,
    /// The last unattended auto-cleanup pass: checkouts it removed with their
    /// proof, and the reason it kept each other candidate (#588). Reporting
    /// only; not part of the digest. `None` before any pass has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_cleanup: Option<crate::AutoCleanupReport>,
    /// Closed checkouts the checkout retirement lane keeps on purpose, by
    /// session id, with the refusing step's own words when it had any.
    /// Reporting only; not part of the digest. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkout_retirement_keeps: Vec<GcRetirementKeep>,
    /// Closed checkouts the retirement lane would remove past the 3-day
    /// deadline, overriding the listed codes, were enforcement on. Reporting
    /// only; not part of the digest. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkout_retirement_would_force: Vec<GcRetirementWouldForce>,
}

/// A plan written before ordering was policy-driven was ordered by session id,
/// which is what oldest-first approximates.
pub(super) fn default_reclaim_order() -> crate::ReclaimOrder {
    crate::ReclaimOrder::OldestFirst
}

/// An older plan carried no budget verdict. Reading it as "cannot be cleared"
/// would raise an alarm about a plan nobody can re-evaluate.
pub(super) fn default_clears_budget() -> bool {
    true
}

/// Every plan written before the cheap path existed came from the full walk,
/// so its totals were measurements. `Unknown` would claim those plans skipped
/// something; they did not.
pub(super) fn default_budget_verdict() -> crate::BudgetVerdict {
    crate::BudgetVerdict::Within
}
