//! The plan, runtime pair and receipts.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub schema: String,
    pub repository_uuid: String,
    pub repository: PathBuf,
    pub home: PathBuf,
    pub uid: u32,
    pub managed_root: PathBuf,
    pub version_directory: PathBuf,
    pub runtime_version: String,
    pub runtime_build_identity: String,
    pub router: PathBuf,
    pub engine: PathBuf,
    pub router_sha256: String,
    pub engine_sha256: String,
    pub directory: PathBuf,
    pub receipt_path: PathBuf,
    pub label: String,
    pub unit_path: PathBuf,
    pub interval_seconds: u64,
    pub generation: String,
    pub unit: String,
    pub digest: String,
}

/// The installer-managed immutable router and engine pair a scheduled
/// service is pinned to (shared with [`crate::host_janitor::service`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimePair {
    pub(crate) managed_root: PathBuf,
    pub(crate) version_directory: PathBuf,
    pub(crate) runtime_version: String,
    pub(crate) runtime_build_identity: String,
    pub(crate) router: PathBuf,
    pub(crate) engine: PathBuf,
    pub(crate) router_sha256: String,
    pub(crate) engine_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ControlReceipt {
    pub(super) schema: String,
    pub(super) plan_digest: String,
    pub(super) generation: String,
    pub(super) action: String,
    pub(super) scheduler_state: String,
    pub(super) operation_result: String,
    pub(super) observed_at_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct LastPassReceipt {
    pub(super) schema: String,
    pub(super) repository_uuid: String,
    pub(super) generation: String,
    pub(super) started_at_unix_ms: u64,
    pub(super) finished_at_unix_ms: u64,
    pub(super) outcome: String,
    pub(super) directories_reclaimed: Option<usize>,
    pub(super) budget_ms: Option<u64>,
    pub(super) disk_pressured: Option<bool>,
    pub(super) legacy_unscoped_state: Option<String>,
    pub(super) error: Option<String>,
    // Per-lane fields, added within v1: absent from older receipts, and
    // ignored by older readers (no `deny_unknown_fields`).
    /// `ran`, or why the artifact cache lane returned at once
    /// ([`crate::ArtifactSweepLane`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) artifact_lane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) entries_reclaimed: Option<usize>,
    /// Logical file bytes observed before unlink plus preparation-cache bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) bytes_reclaimed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) checkouts_removed: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) checkouts_kept: Option<usize>,
    /// The trash as this pass found it (the last observation on a failed
    /// pass).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) trash: Option<crate::CheckoutTrashBacklog>,
    /// Entries the paced deleter removed from the deletable backlog since
    /// the previous pass (a floor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) trash_entries_drained: Option<usize>,
    /// Entries that left the deletable backlog since the previous pass
    /// without being deleted: their identity changed, they reached the
    /// failure cap, or a process uses them. Never counted as drained.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) trash_entries_held_back: Option<usize>,
    /// Set when the pass reclaimed nothing: the one cause that explains it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reclaimed_nothing_because: Option<String>,
    /// Consecutive passes, this one included, that reclaimed nothing.
    #[serde(default)]
    pub(super) passes_without_reclaim: u64,
    /// When the first of those passes started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unreclaimed_since_unix_ms: Option<u64>,
}
