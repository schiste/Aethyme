//! What one ledger pass reports.

use super::*;

/// Counters per class, kept across passes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassTelemetry {
    pub evictions: u64,
    pub bytes_reclaimed: u64,
    /// When the class went over budget, while it still is.
    pub over_budget_since_ms: Option<u64>,
    /// Time spent over budget, excluding the current stretch.
    pub over_budget_ms_total: u64,
}

/// Recovery archive expiry counters: removed by age (cumulative), and, as
/// of the last pass, kept by a marker and expiring within the notice week.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveTelemetry {
    pub expired: u64,
    pub expired_bytes: u64,
    pub kept: u64,
    pub kept_bytes: u64,
    pub noticed: u64,
    pub noticed_bytes: u64,
    /// Passes that removed nothing by age because the clock went back or no
    /// pass ran for over a week, and the notices those passes restarted
    /// (cumulative).
    #[serde(default)]
    pub paused: u64,
    #[serde(default)]
    pub notices_reset: u64,
}

/// Free space of one volume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Volume {
    pub device: u64,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub measured_at_ms: u64,
    /// Times a pass found it below the floor.
    #[serde(default)]
    pub floor_breaches: u64,
}

/// What the last worker pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassReport {
    pub started_at_ms: u64,
    pub phases_ms: BTreeMap<String, u64>,
    pub measured: Vec<String>,
    /// Entries whose walk the deadline interrupted (resumed next pass).
    pub resumable: Vec<String>,
    pub evicted: Vec<String>,
    pub bytes_reclaimed: u64,
    pub skipped: Vec<String>,
    /// Recovery archives kept over budget because their work is not landed.
    pub unlanded_archives: Vec<String>,
    /// Of those, archives kept at their retention age because they hold
    /// unlanded work (never expired by age alone).
    #[serde(default)]
    pub unlanded_archives_at_age: Vec<String>,
    /// Why age expiry was paused this pass (`clock_went_back` or
    /// `gap_over_7_days`), and how many notices it restarted.
    #[serde(default)]
    pub age_expiry_paused: Option<String>,
    #[serde(default)]
    pub notices_reset: u64,
    pub pressure: bool,
    /// How this pass proved recovery archives landed: each decision's
    /// count, from [`landing::LandingStats`] (tip reads, cached answers,
    /// probes, timeouts, forward moves and resets).
    #[serde(default)]
    pub landing: BTreeMap<String, u64>,
    /// Recovery archives kept because their landing could not be proven
    /// either way this pass (a budget, a deadline, a Git failure): not
    /// counted as unlanded.
    #[serde(default)]
    pub unproven_archives: Vec<String>,
    /// Why `storage.toml` could not be read: this pass ran on default
    /// budgets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_error: Option<String>,
    /// The recovery archive floor, per volume holding archives.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archive_floor: Vec<archive_floor::FloorReport>,
    /// Where archives and gate caches went and what moved, when
    /// `storage.toml` `[placement]` places either off the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<placement::PlacementReport>,
    /// What pruning superseded workspace build units out of over-budget gate
    /// caches did this pass; `None` when no gate cache was over budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_cache_prune: Option<gate_prune::GatePruneReport>,
    /// What the artifact max age removed outside the ledger's classes this
    /// pass (session scratch and main-checkout Cargo targets, leftover
    /// worktree roots); `None` when it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_age: Option<artifact_age::ArtifactAgeReport>,
}
