//! What status says about placement.

use super::*;

/// What `storage status` shows of placement: configured and actual
/// location of each kind, why a storage placement fell back, the storage
/// root, the roots that received archives and the migration's totals.
/// Cheap: one small file read and a few metadata reads.
pub fn status(host_state: &Path) -> serde_json::Value {
    let (placement, error) = Placement::load(host_state);
    let describe = |data: Data| {
        let resolved = if error.is_some() {
            Resolved::host(Location::Host, Some(Fallback::ConfigInvalid))
        } else {
            resolve_with(host_state, &placement, data)
        };
        let placed = if resolved.on_storage().is_some() {
            Location::Storage
        } else {
            Location::Host
        };
        serde_json::json!({
            "configured": resolved.configured.as_str(),
            "placed": placed.as_str(),
            "fallback": resolved.fallback.map(Fallback::as_str),
        })
    };
    serde_json::json!({
        "recovery_archives": describe(Data::RecoveryArchives),
        "gate_caches": describe(Data::GateCaches),
        "storage_root": select_storage_root(host_state, &placement).ok(),
        "error": error,
        "archive_storage_roots": recorded_archive_storage_roots(host_state),
        "migration": MigrationState::load(host_state),
    })
}

/// What placement did in one storage worker pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementReport {
    /// Where new archives and gate caches go now (`host` or `storage`).
    pub recovery_archives: String,
    pub gate_caches: String,
    /// Why a storage placement fell back to the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_archives_fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_caches_fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_root: Option<PathBuf>,
    pub archives_migrated: u64,
    pub bytes_migrated: u64,
    /// Files copied across volumes this pass (0 for renames).
    #[serde(default)]
    pub files_migrated: u64,
    /// Not moved this pass, for a reason a later pass may lift (partial,
    /// incomplete, its repository's lifecycle lock busy).
    pub archives_skipped: u64,
    pub archives_failed: u64,
    /// Archives still in host state once the pass stopped.
    pub archives_left: u64,
    /// Why the migration stopped: `done`, `deadline`, `throttled` (past
    /// the throttled lane's budget while foreground work or memory pressure
    /// holds it there), `per_pass_cap` or `lock_lost`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration_stop: Option<String>,
    /// How long the migration ran this pass.
    #[serde(default)]
    pub migration_elapsed_ms: u64,
    /// Archives moved while in the ordinary lane (no foreground work).
    #[serde(default)]
    pub archives_migrated_ordinary: u64,
    /// Times the lane changed (ordinary to throttled or back) this pass.
    #[serde(default)]
    pub migration_lane_changes: u64,
    /// The ids moved this pass, for the ledger (not persisted).
    #[serde(skip)]
    pub moved: Vec<String>,
    pub host_gate_caches_evicted: u64,
    pub host_gate_cache_bytes_evicted: u64,
    /// The first reasons archives were skipped or failed, and host gate
    /// caches kept: `<id>: <reason>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

impl PlacementReport {
    pub(super) fn reason(&mut self, id: &str, why: &str) {
        if self.reasons.len() < NAMED_REASONS {
            self.reasons.push(format!("{id}: {why}"));
        }
    }
}
