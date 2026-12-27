//! What probing, inventory and recovery report.

use super::*;

/// A read-only classification. It is not authority to mutate any path.
/// Callers must hold the same per-repository preparation-cache lease from
/// classification through each operation, recheck pinned directory and file
/// identities immediately before mutation, and retain the debt on uncertainty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryStep {
    RenameOriginalStore,
    RemoveRetiredStore,
    CreateFreshStore,
    ClearCompletedDebt,
    Conflict,
}

/// Names that may contain an unfinished rotation. This is only bounded
/// discovery; each candidate must be re-opened and validated under its
/// repository lease before it can authorize recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebtInventory {
    pub(crate) repositories: Vec<String>,
    pub(crate) blocked_repositories: BTreeSet<String>,
    pub(crate) complete: bool,
    /// An unclassifiable control name might belong to any old legacy-retired
    /// tree, so the caller must withhold all legacy retired cleanup this pass.
    pub(crate) block_legacy_retired: bool,
}

impl DebtInventory {
    pub(super) fn empty() -> Self {
        Self {
            repositories: Vec::new(),
            blocked_repositories: BTreeSet::new(),
            complete: true,
            block_legacy_retired: false,
        }
    }
}

/// Bounded, read-only signal used by ordinary broker open to notice a crash
/// between publishing rotation debt and requesting the cache-only worker.
/// `Unknown` is deliberately fail-closed: it wakes the existing recovery
/// path but never grants mutation authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebtProbe {
    NoDebt,
    Pending,
    Unknown,
}

/// Exact progress from one repository's debt recovery. Rotation recovery does
/// not guess bytes from paths; `bytes_reclaimed` remains zero unless a caller
/// has an independent measured count. Entry counts come from successful
/// unlink operations and are retained on interruption.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RecoveryProgress {
    pub(crate) found_debt: bool,
    pub(crate) complete: bool,
    pub(crate) bytes_reclaimed: u64,
    pub(crate) entries_reclaimed: usize,
}

#[derive(Debug)]
pub(crate) struct RecoveryError {
    pub(crate) source: io::Error,
    pub(crate) progress: RecoveryProgress,
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.source.fmt(formatter)
    }
}

impl std::error::Error for RecoveryError {}
