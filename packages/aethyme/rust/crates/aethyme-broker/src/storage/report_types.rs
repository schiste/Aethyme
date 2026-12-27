//! The entries, roots and candidates of a plan.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageEntry {
    /// Normalised absolute path of the direct child being reconciled.
    pub path: PathBuf,
    pub on_disk: bool,
    pub git_registered: bool,
    pub ledger_claimed: bool,
    pub missing_from: Vec<StorageSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<StorageDirectoryKind>,
    pub git_marker: bool,
    pub session_ids: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageReconciliation {
    pub schema_version: u32,
    pub on_disk_count: usize,
    pub git_registered_count: usize,
    pub ledger_claimed_count: usize,
    /// Worktrees the session ledger records as removed on purpose: every
    /// session naming the path finished its cleanup, and neither the disk nor
    /// Git still has it. That is the correct end state of a finished session,
    /// not drift, so these paths are counted here and left out of `entries`
    /// and `ledger_claimed_count`.
    #[serde(default)]
    pub retired_count: usize,
    /// The union of the three sets, less retired worktrees. `missing_from` is
    /// empty only when all three sources agree about the path.
    pub entries: Vec<StorageEntry>,
}

/// A local branch ref that is either named by the broker session ledger or
/// uses the broker's `agent/` namespace without a matching ledger record.
/// This is an inventory only: it never authorizes branch deletion.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageBranchEntry {
    /// Branch name without the `refs/heads/` prefix.
    pub name: String,
    pub head: String,
    /// Every session record that names this branch, including cleaned rows.
    pub session_ids: Vec<i64>,
    /// Session rows that have not completed cleanup and therefore still hold
    /// the branch in the broker's ownership ledger.
    pub uncleared_session_ids: Vec<i64>,
    /// Registered Git worktrees that currently check out this branch.
    pub checked_out_paths: Vec<PathBuf>,
    pub ownership: StorageBranchOwnership,
    /// Why this inventory keeps the ref visible and what must be reviewed
    /// before a separate cleanup workflow could remove it.
    pub retention_reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageBranchOwnership {
    SessionLedger,
    Unknown,
    /// The repository's integration or default branch. No session owns it,
    /// even when an old ledger row (an adopted main checkout) names it.
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageRoot {
    /// Normalised absolute path of one direct entry beneath the host storage
    /// container. Non-directory entries are retained in the inventory as
    /// blockers so the host scan does not silently hide unexpected state.
    pub path: PathBuf,
    pub filesystem_kind: StorageFilesystemKind,
    pub repository_key: Option<String>,
    pub repository_root: Option<PathBuf>,
    pub marker_status: StorageMarkerStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker_sha256: Option<String>,
    /// `None` means the marker was absent or unreadable; otherwise this is a
    /// direct observation of whether the marker's repository checkout exists.
    pub owner_exists: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_days: Option<u32>,
    /// Count of on-disk direct child directories. A child may still be a
    /// stray directory; the reconciliation gives the exact classification.
    pub worktree_count: usize,
    pub on_disk_directory_count: usize,
    pub git_registered_count: usize,
    pub ledger_claimed_count: usize,
    /// See [`StorageReconciliation::retired_count`].
    #[serde(default)]
    pub retired_count: usize,
    /// True when the root holds nothing but the broker's own bookkeeping --
    /// its ownership marker, the build defaults it writes, reclaim review
    /// snapshots -- and no worktree, stray directory or other file.
    #[serde(default)]
    pub empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub sized: bool,
    pub reconciliation: StorageReconciliation,
    /// Whether the owner checkout's local refs were read successfully. False
    /// means an absent/unreadable owner or failed `for-each-ref`; it is never
    /// interpreted as an empty branch inventory.
    #[serde(default)]
    pub session_branch_inventory_complete: bool,
    /// Session-owned refs plus unclaimed `agent/` refs. An unclaimed ref is
    /// reported as unknown ownership and retained for review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_branches: Vec<StorageBranchEntry>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageCandidate {
    pub kind: StorageCandidateKind,
    /// The path that apply is authorized to remove.
    pub path: PathBuf,
    /// The containing repository root under the host container. For an
    /// orphan this equals `path`; for a stray it is its owning host root.
    pub root_path: PathBuf,
    pub repository_key: String,
    pub repository_root: PathBuf,
    /// Whether the reviewed stray directory carried a `.git` entry. This is
    /// part of the decision witness: a new Git marker may be an interrupted
    /// worktree, so apply must require a fresh review even when the path and
    /// broker claims are unchanged.
    pub git_marker: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_inodes: Option<u64>,
    pub reason: String,
    /// Exact ownership-marker bytes are the root witness at apply time.
    pub marker_sha256: String,
}
