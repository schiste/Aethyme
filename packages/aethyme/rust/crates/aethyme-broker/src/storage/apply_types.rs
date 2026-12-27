//! What an apply reports.

use super::*;

/// One directory under `recovery-archives/` and what it holds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageRecoveryArchiveGroup {
    pub path: PathBuf,
    pub archive_count: usize,
    /// Archives carrying a manifest `finish cleanup resolve --archive` wrote.
    /// The rest were made outside the broker and are never proposed by
    /// `gc plan`; only a person can decide what they are worth.
    pub broker_archive_count: usize,
    /// `None` until the directory has been measured.
    pub estimated_bytes: Option<u64>,
    /// The oldest archive's creation time (from its manifest, else the
    /// directory's modification time).
    pub oldest_created_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageAppliedItem {
    pub kind: StorageCandidateKind,
    pub path: PathBuf,
    /// Logical byte accounting for removed content, not an observed increase
    /// in filesystem free space. Shared extents, hard links and concurrent
    /// writers can make physical reclamation differ.
    pub reclaimed_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageApplyFailure {
    pub kind: StorageCandidateKind,
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StorageApplyReport {
    pub schema_version: u32,
    pub digest: String,
    pub complete: bool,
    pub applied: Vec<StorageAppliedItem>,
    pub failures: Vec<StorageApplyFailure>,
    /// Logical byte accounting for removed content, not an observed increase
    /// in filesystem free space. Shared extents, hard links and concurrent
    /// writers can make physical reclamation differ.
    pub reclaimed_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovery_action: Option<String>,
}
