//! Storage while a step runs.

use super::*;

pub(super) fn preparation_storage_with(
    paths: &[PathBuf],
    unavailable: impl FnMut(&Path) -> Option<String>,
    headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Result<(), PreparationError> {
    preparation_storage_within(
        paths,
        unavailable,
        headroom,
        crate::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    )
}

/// What a running step's heartbeat requires, never the build reserve (which
/// is checked before each step is dispatched): the install's own volumes
/// (`install`: the worktree and the shared cache directory) keep
/// [`outcome_recovery::INSTALL_RESERVE_BYTES`], so an install cannot drive
/// them to zero; the broker's state (`bookkeeping`: `.aethyme` and the host
/// resource database) keeps [`outcome_recovery::BOOKKEEPING_RESERVE_BYTES`],
/// room to record the outcome. Under the build reserve a heartbeat stopped
/// installs that had run for 20 minutes because the host state disk dipped
/// to 8 GiB.
pub(super) fn require_running_step_storage(
    main_root: &Path,
    install: &[PathBuf],
    bookkeeping: &[PathBuf],
    binding: Option<&crate::broker::PreparationCacheRootBinding>,
) -> Result<(), PreparationError> {
    running_step_storage_with(
        install,
        bookkeeping,
        crate::verification::removable_volume_unavailable_reason,
        |path| crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
    )?;
    ensure_preparation_cache_root_binding(binding)
}

/// [`require_running_step_storage`]'s floors, with the probes injected.
pub(super) fn running_step_storage_with(
    install: &[PathBuf],
    bookkeeping: &[PathBuf],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
) -> Result<(), PreparationError> {
    preparation_storage_within(
        install,
        &mut unavailable,
        &mut headroom,
        outcome_recovery::INSTALL_RESERVE_BYTES,
        outcome_recovery::INSTALL_RESERVE_INODES,
    )?;
    preparation_storage_within(
        bookkeeping,
        unavailable,
        headroom,
        outcome_recovery::BOOKKEEPING_RESERVE_BYTES,
        outcome_recovery::BOOKKEEPING_RESERVE_INODES,
    )
}

pub(super) fn preparation_storage_within(
    paths: &[PathBuf],
    mut unavailable: impl FnMut(&Path) -> Option<String>,
    mut headroom: impl FnMut(&Path) -> Option<crate::disk_headroom::DiskHeadroom>,
    required_bytes: u64,
    required_inodes: u64,
) -> Result<(), PreparationError> {
    for path in paths {
        let reason = unavailable(path).or_else(|| {
            let reading = headroom(path);
            crate::disk_headroom::refusal_with_headroom(
                reading.map(|reading| reading.bytes),
                reading.and_then(|reading| reading.inodes),
                required_bytes,
                required_inodes,
            )
        });
        if let Some(reason) = reason {
            return Err(PreparationError::StorageUnavailable {
                path: path.clone(),
                reason,
            });
        }
    }
    Ok(())
}
