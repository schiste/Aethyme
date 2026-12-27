//! Fail-closed inventory API for platforms without the descriptor-relative
//! rotation recovery primitives used by `preparation_rotation_debt.rs`.

use std::collections::BTreeSet;
use std::fs::File;
use std::io;
use std::path::Path;
use std::time::Instant;

#[path = "preparation_rotation_debt_unsupported/guarded_recovery.rs"]
mod guarded_recovery;
#[path = "preparation_rotation_debt_unsupported/recovery.rs"]
mod recovery;
#[path = "preparation_rotation_debt_unsupported/root_capture.rs"]
mod root_capture;

pub(crate) use guarded_recovery::recover_with_root_guard;
pub(crate) use recovery::{cache_root_absent_under_observed_parent, inventory, probe, recover};
pub(crate) use root_capture::{
    capture_preparation_cache_root, ensure_preparation_cache_root_child,
    initialize_preparation_cache_root, recheck_preparation_cache_root,
};

/// Platform placeholder for filesystem identity checks. Operations that need
/// descriptor-relative identity capture fail closed through `capture`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DirectoryIdentity;

impl DirectoryIdentity {
    pub(crate) fn capture(_path: &Path) -> io::Result<Self> {
        Err(unsupported())
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        Err(unsupported())
    }

    pub(crate) fn same_filesystem(&self, _other: &Self) -> bool {
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DebtInventory {
    pub(crate) repositories: Vec<String>,
    pub(crate) blocked_repositories: BTreeSet<String>,
    pub(crate) complete: bool,
    pub(crate) block_legacy_retired: bool,
}

/// Fail-closed result for the bounded startup probe on unsupported platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebtProbe {
    NoDebt,
    Pending,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RecoveryProgress {
    pub(crate) found_debt: bool,
    pub(crate) complete: bool,
    pub(crate) bytes_reclaimed: u64,
    pub(crate) entries_reclaimed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreparationCacheRootCaptureState {
    Uninitialized,
    Marked {
        coordinator_db_path: std::path::PathBuf,
        nonce: String,
        cache_root_identity: Option<Vec<u8>>,
    },
}

#[derive(Debug)]
pub(crate) struct PreparationCacheRootCapture {
    pub(crate) directory: File,
    pub(crate) identity: Vec<u8>,
    pub(crate) state: PreparationCacheRootCaptureState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InitializedPreparationCacheRoot {
    pub(crate) nonce: String,
    pub(crate) root_identity: Vec<u8>,
    pub(crate) cache_root_identity: Vec<u8>,
    pub(crate) coordinator_db_path: std::path::PathBuf,
}

#[derive(Debug)]
pub(crate) struct RecoveryError {
    pub(crate) source: io::Error,
    pub(crate) progress: RecoveryProgress,
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "preparation-cache rotation recovery requires Linux or macOS descriptor-relative filesystem APIs",
    )
}
