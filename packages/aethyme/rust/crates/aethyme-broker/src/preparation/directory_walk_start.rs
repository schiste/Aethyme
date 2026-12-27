//! Starting the counted walk.

use super::*;

/// What a walk counted: entries it measured, and entries it skipped because
/// they vanished or were replaced while it ran (concurrent walks only).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct SharedCacheWalkCounts {
    pub(super) entries: u64,
    pub(super) skipped: u64,
}

/// Whether anything may change the tree while it is walked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SharedCacheScanConcurrency {
    /// The caller holds the cache alone: any change is a refusal.
    Exclusive,
    /// The caller holds no lease (the background measurement): an entry
    /// that vanishes or is replaced between listing and inspection is
    /// skipped, because a running preparation step may be writing the store.
    /// The total is then an estimate; it decides only whether a rotation is
    /// due, and the rotation itself runs under the lease with its own proofs.
    Concurrent,
}

/// The walk behind [`directory_inventory_fd_relative_with_progress`], also
/// returning what it counted and skipped. `on_entry` sees the running entry and
/// byte counts after each counted entry and may stop the walk with an error.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn directory_inventory_fd_relative_walk<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    concurrency: SharedCacheScanConcurrency,
    before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    on_entry: &mut dyn FnMut(u64, u64) -> Result<(), PreparationError>,
) -> Result<(SharedCacheInventory, SharedCacheWalkCounts), PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    let mut counted = SharedCacheWalkCounts::default();
    let inventory = directory_inventory_fd_relative_walk_counted(
        path,
        limits,
        stop_above_bytes,
        concurrency,
        before_open,
        progress,
        on_entry,
        &mut counted,
    )?;
    Ok((inventory, counted))
}
