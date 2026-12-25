//! The plan and its summary.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageSummary {
    pub root_count: usize,
    pub on_disk_directory_count: usize,
    pub owner_present_count: usize,
    pub owner_missing_count: usize,
    pub orphan_root_count: usize,
    pub stray_directory_count: usize,
    #[serde(default)]
    pub empty_root_count: usize,
    pub candidate_count: usize,
    pub primary_checkout_count: usize,
    pub primary_artifact_count: usize,
    pub primary_candidate_count: usize,
    #[serde(default)]
    pub preparation_entry_count: usize,
    #[serde(default)]
    pub preparation_candidate_count: usize,
    #[serde(default)]
    pub broker_branch_ref_count: usize,
    #[serde(default)]
    pub unclaimed_agent_branch_ref_count: usize,
    #[serde(default)]
    pub incomplete_branch_inventory_root_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation_reclaimable_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation_reclaimable_inodes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reclaimable_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaimable_inodes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_reclaimable_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_reclaimable_inodes: Option<u64>,
    pub sized: bool,
}

/// One entry in the shared preparation cache.
///
/// The cache lives beside the host resource database, independently of where
/// this repository places its worktrees.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePreparationEntry {
    pub path: PathBuf,
    pub repository: String,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reclaimable: bool,
    pub reason: String,
}

/// One preparation-cache entry the plan offers to remove.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePreparationCandidate {
    pub path: PathBuf,
    pub repository: String,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
}

/// One enrolled primary checkout included in the host storage inventory.
///
/// A dirty checkout is reported as a whole-checkout blocker. Its recognized
/// artifacts remain visible for accounting, but none of them enters the
/// reviewed deletion candidate set.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePrimaryCheckout {
    pub path: PathBuf,
    pub repository_key: String,
    pub clean: bool,
    pub dirty_paths: Vec<String>,
    pub artifacts: Vec<StoragePrimaryArtifact>,
    /// Shared Git metadata is accounted even when source edits block artifact deletion.
    /// These entries never authorize recursive deletion. Sizes are logical bytes.
    #[serde(default)]
    pub git_storage: Vec<StorageGitEntry>,
    pub blockers: Vec<String>,
}

/// Non-overlapping shared Git storage categories, retained by checkout cleanup.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageGitEntry {
    pub path: PathBuf,
    pub category: String,
    /// Unknown when measurement is deferred, inaccessible or over budget.
    pub estimated_bytes: Option<u64>,
    pub estimated_inodes: Option<u64>,
    pub measured_at_ms: Option<i64>,
    #[serde(default)]
    pub blockers: Vec<String>,
    pub maintenance: String,
}

/// One recognized regenerable directory beneath an enrolled primary checkout.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePrimaryArtifact {
    pub path: PathBuf,
    pub name: String,
    pub ignored: bool,
    pub tracked: bool,
    pub reclaimable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
}

/// A primary-checkout artifact authorized by the reviewed storage plan.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePrimaryCandidate {
    pub path: PathBuf,
    pub checkout_path: PathBuf,
    pub repository_key: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoragePlan {
    pub schema_version: u32,
    pub evaluated_at: i64,
    pub storage_root: PathBuf,
    /// The invoking repository's policy is the only policy still available
    /// when a marker names a repository that has been deleted. Existing
    /// owners are never modified by this command; their own repository-local
    /// cleanup remains the policy unit.
    pub orphan_worktree_roots_days: u32,
    pub digest: String,
    pub roots: Vec<StorageRoot>,
    pub candidates: Vec<StorageCandidate>,
    pub primary_checkouts: Vec<StoragePrimaryCheckout>,
    pub primary_candidates: Vec<StoragePrimaryCandidate>,
    #[serde(default)]
    pub preparation_entries: Vec<StoragePreparationEntry>,
    #[serde(default)]
    pub preparation_candidates: Vec<StoragePreparationCandidate>,
    pub summary: StorageSummary,
    pub warnings: Vec<String>,
    /// Recovery archive directories beside the worktree container, one per
    /// repository (or per hand-made kit). Reporting only: host storage never
    /// removes an archive, and these are not part of the digest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recovery_archives: Vec<StorageRecoveryArchiveGroup>,
}
