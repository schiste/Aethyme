//! The full sweep report.

use super::*;

/// Result of an explicit `gc sweep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactSweepLegacyUnscopedState {
    Clear,
    UnknownPending,
}

/// Result of an explicit `gc sweep`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ArtifactSweepReport {
    pub at_ms: i64,
    pub scope: String,
    pub directories_reclaimed: usize,
    pub entries_reclaimed: usize,
    /// Logical regular-file lengths observed before entries whose unlink later
    /// succeeded. Concurrent writers can change lengths between observation
    /// and unlink; preparation-cache bytes are reported separately.
    pub observed_logical_file_bytes: u64,
    pub preparation_cache_bytes_reclaimed: u64,
    pub bytes_accounting_complete: bool,
    pub blockers: ArtifactSweepBlockerSummary,
    pub headroom_threshold_bytes: u64,
    /// Completion covers the artifact cache lane. Whole-checkout cleanup is
    /// represented independently by `auto_cleanup`.
    pub complete: bool,
    pub budget_ms: u64,
    pub disk_pressured: bool,
    /// Whether durable pre-namespace state remains outside this context's
    /// scoped sweep. The legacy values are inspected but never changed.
    pub legacy_unscoped_state: ArtifactSweepLegacyUnscopedState,
    /// Whether the artifact cache lane ran, or why it did not.
    pub artifact_lane: ArtifactSweepLane,
    /// The checkout trash after this pass's confirmations.
    pub checkout_trash: CheckoutTrashBacklog,
    /// Disposable checkouts removed or kept by this sweep (#588).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_cleanup: Option<crate::AutoCleanupReport>,
}
