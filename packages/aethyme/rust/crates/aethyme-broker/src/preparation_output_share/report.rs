//! What one sharing pass did.

use super::*;

/// One preparation's output sharing, persisted with the package-store report
/// and attached to the `submit prepare` command metric.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct OutputShareReport {
    pub state: Option<OutputShareState>,
    /// Why the pass was skipped or stopped early.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    /// Output roots, relative to the checkout.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<String>,
    /// Roots skipped because their sampled large files already shared their
    /// blocks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots_already_shared: Vec<String>,
    pub files_scanned: u64,
    pub bytes_scanned: u64,
    pub files_already_shared: u64,
    pub files_cloned_from_pool: u64,
    pub bytes_cloned_from_pool: u64,
    pub files_added_to_pool: u64,
    pub bytes_added_to_pool: u64,
    /// Candidates left alone: more than one link, or changed while hashed.
    pub files_left_alone: u64,
    pub files_failed: u64,
    /// Python bytecode candidates, neither hashed nor pooled.
    #[serde(default)]
    pub files_skipped_bytecode: u64,
    #[serde(default)]
    pub bytes_skipped_bytecode: u64,
    /// Pool entries read in full to check their content against their name.
    #[serde(default)]
    pub pool_entries_hashed: u64,
    #[serde(default)]
    pub pool_bytes_hashed: u64,
    /// Pool entries not read again: their identity is the one an earlier
    /// preparation hashed.
    #[serde(default)]
    pub pool_entries_verified_by_record: u64,
    #[serde(default)]
    pub pool_bytes_verified_by_record: u64,
    /// The record of hashed entries was present but unusable.
    #[serde(default)]
    pub verification_record_ignored: bool,
    /// The record of hashed entries could not be written.
    #[serde(default)]
    pub verification_record_write_failed: bool,
    /// Pool entries whose content did not match their name, removed; the
    /// files they would have replaced keep their own copy.
    #[serde(default)]
    pub pool_entries_rejected: u64,
    /// Temporaries left by an interrupted earlier pass, removed.
    #[serde(default)]
    pub stale_temporaries_removed: u64,
    /// Bytes the walked roots owned alone before and after the pass. Files
    /// added to the pool count as shared afterwards: the pool holds one copy
    /// for every later checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_bytes_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_bytes_after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_bytes_method: Option<UniqueBytesMethod>,
    pub elapsed_ms: u64,
}

impl OutputShareReport {
    pub(crate) fn skipped(reason: impl Into<String>) -> Self {
        Self {
            state: Some(OutputShareState::Skipped),
            fallback_reason: Some(reason.into()),
            ..Self::default()
        }
    }

    /// The command-metric form: counters and the reason, not the paths.
    pub(crate) fn metric(&self, import_method: PackageImportMethod) -> serde_json::Value {
        serde_json::json!({
            "import_method": import_method,
            "state": self.state,
            "fallback_reason": self.fallback_reason,
            "roots": self.roots.len(),
            "roots_already_shared": self.roots_already_shared.len(),
            "files_scanned": self.files_scanned,
            "bytes_scanned": self.bytes_scanned,
            "files_already_shared": self.files_already_shared,
            "files_cloned_from_pool": self.files_cloned_from_pool,
            "bytes_cloned_from_pool": self.bytes_cloned_from_pool,
            "files_added_to_pool": self.files_added_to_pool,
            "bytes_added_to_pool": self.bytes_added_to_pool,
            "files_left_alone": self.files_left_alone,
            "files_failed": self.files_failed,
            "files_skipped_bytecode": self.files_skipped_bytecode,
            "bytes_skipped_bytecode": self.bytes_skipped_bytecode,
            "pool_entries_hashed": self.pool_entries_hashed,
            "pool_bytes_hashed": self.pool_bytes_hashed,
            "pool_entries_verified_by_record": self.pool_entries_verified_by_record,
            "pool_bytes_verified_by_record": self.pool_bytes_verified_by_record,
            "verification_record_ignored": self.verification_record_ignored,
            "verification_record_write_failed": self.verification_record_write_failed,
            "pool_entries_rejected": self.pool_entries_rejected,
            "stale_temporaries_removed": self.stale_temporaries_removed,
            "unique_bytes_before": self.unique_bytes_before,
            "unique_bytes_after": self.unique_bytes_after,
            "unique_bytes_method": self.unique_bytes_method,
            "elapsed_ms": self.elapsed_ms,
        })
    }
}
