//! The cleanup-resolve plan and its outcome.

use super::*;

#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupResolvePlan {
    pub schema_version: u32,
    /// Binds repository, branch, checkout and preserved content. Ordinary
    /// schema-4 confirmations leave delivery snapshots outside this stable
    /// content digest; retirement confirmations additionally bind the exact
    /// delivery-target vector and root-availability proof. Replan on upgrade.
    pub digest: String,
    pub session_id: i64,
    /// Current recorded origin of this exact cleanup target. Batch retirement
    /// confirmations bind it alongside the path and per-item content digest.
    pub target_origin: SessionOrigin,
    /// Archive format selected by the reviewed operation. Retirement uses a
    /// new schema so older binaries refuse it rather than ignore its retention
    /// promise.
    pub recovery_archive_schema_version: u32,
    /// Immutable minimum age before GC may propose this archive, in ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_archive_retention_ms: Option<u64>,
    /// The exact explicit mode captured by a retirement plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retirement_allow_adopted: Option<bool>,
    /// Present for automatic retirement and binds the persisted checkout-owner
    /// witness into the durable archive receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retirement_witness_sha256: Option<String>,
    pub repository_path: String,
    pub worktree_path: String,
    pub branch_ref: String,
    /// The registered session branch tip captured with the worktree HEAD.
    pub branch_tip: Option<String>,
    /// The symbolic branch currently checked out in the worktree. `None`
    /// means HEAD is detached; when present, its captured tip equals `head`.
    pub checkout_branch_ref: Option<String>,
    pub checkout_branch_tip: Option<String>,
    /// Root refs and the delivery snapshot's proof of whether each needs a
    /// recovery bundle. Landed roots remain recorded without bloating bundles.
    pub recovery_root_proofs: Vec<RecoveryRootProof>,
    pub disposition: CleanupDisposition,
    /// Why cleanup alone refuses this worktree.
    pub reason: String,
    pub head: String,
    /// The commits cleanup judges against; the bundle excludes all of them.
    pub delivery_targets: Vec<String>,
    /// A landing verdict, or an explicit note that recovery planning skipped
    /// the expensive exact-content search.
    pub landing: RecoveryLandingAssessment,
    /// Commits no delivery target holds, newest first. Empty means no bundle.
    pub unlanded_commits: Vec<String>,
    pub staged_patch_bytes: u64,
    pub staged_patch_sha256: String,
    pub unstaged_patch_bytes: u64,
    pub unstaged_patch_sha256: String,
    pub untracked_files: Vec<ArchivedFile>,
    pub untracked_bytes: u64,
    /// Every Git ignored root and the policy classification used to decide
    /// whether it is archived or discarded as generated output.
    pub ignored_paths: Vec<IgnoredPath>,
    /// Protected standalone ignored files and links, stored under `ignored/`.
    pub ignored_files: Vec<ArchivedFile>,
    pub ignored_bytes: u64,
    /// Digest of the strict/regenerable policy inputs bound into `digest`.
    pub ignored_policy_sha256: String,
    /// The directory the archive will be written beneath.
    pub archive_root: PathBuf,
    pub apply_command: String,
    /// The existing discard path, named so the choice is explicit.
    pub discard_command: String,
}

/// Recovery's landing-proof assessment. The known verdict keeps its legacy
/// JSON shape; recovery planning records its intentional omission separately.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(untagged)]
pub enum RecoveryLandingAssessment {
    Verdict(crate::LandingVerdict),
    NotEvaluatedForRecovery { state: RecoveryLandingState },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryLandingState {
    NotEvaluatedForRecovery,
}

/// What a confirmed resolve did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CleanupResolveOutcome {
    pub plan: CleanupResolvePlan,
    /// The verified archive. It is kept even when the removal below fails.
    pub archive: PathBuf,
    pub worktree_removed: bool,
    /// Why removal failed after the archive was verified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup_error: Option<String>,
}
