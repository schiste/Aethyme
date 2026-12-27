//! Storage headroom for slots and graph snapshots.

use super::*;

pub(crate) fn ensure_slot_storage_available(
    main_root: &Path,
    path: &Path,
) -> Result<(), std::io::Error> {
    if let Some(reason) = removable_volume_unavailable_reason(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, reason));
    }
    if let Some(reason) = slot_headroom_refusal(main_root, path) {
        return Err(std::io::Error::new(std::io::ErrorKind::StorageFull, reason));
    }
    Ok(())
}

/// Admit the inventoried exact-tree copy as well as the recovery reserve.
/// This is a conservative preflight, not a filesystem quota or a reservation
/// against concurrent writers. Unknown byte capacity refuses the copy.
pub(crate) fn ensure_graph_snapshot_storage_available(
    main_root: &Path,
    path: &Path,
    projected_bytes: u64,
    projected_inodes: u64,
) -> Result<(), std::io::Error> {
    ensure_slot_storage_available(main_root, path)?;
    graph_snapshot_headroom(
        crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
        projected_bytes,
        projected_inodes,
    )
}

pub(super) fn graph_snapshot_headroom(
    available: Option<crate::disk_headroom::DiskHeadroom>,
    projected_bytes: u64,
    projected_inodes: u64,
) -> Result<(), std::io::Error> {
    let invalid = || std::io::Error::other("graph snapshot capacity estimate overflow");
    // Allow for the worktree, independent Git objects and generation scratch.
    // The bounded inventory is a separate limit; this multiplier does not
    // promise to cap later generator output or concurrent filesystem use.
    let required_bytes = projected_bytes
        .checked_mul(3)
        .and_then(|bytes| bytes.checked_add(256 * 1024 * 1024))
        .and_then(|bytes| bytes.checked_add(crate::DEFAULT_GATE_HEADROOM_BYTES))
        .ok_or_else(invalid)?;
    let required_inodes = projected_inodes
        .checked_mul(3)
        .and_then(|inodes| inodes.checked_add(1024))
        .and_then(|inodes| inodes.checked_add(crate::disk_headroom::MIN_GATE_HEADROOM_INODES))
        .ok_or_else(invalid)?;
    let available = available.ok_or_else(|| {
        std::io::Error::other("cannot measure destination capacity for graph snapshot")
    })?;
    if let Some(reason) = crate::disk_headroom::refusal_with_headroom(
        Some(available.bytes),
        available.inodes,
        required_bytes,
        required_inodes,
    ) {
        return Err(std::io::Error::new(std::io::ErrorKind::StorageFull, reason));
    }
    Ok(())
}

pub(super) fn graph_snapshot_capacity_refusal(
    main_root: &Path,
    path: &Path,
    projected_bytes: u64,
    projected_inodes: u64,
) -> Option<String> {
    graph_snapshot_headroom(
        crate::disk_headroom::available_headroom_at_or_above_for(main_root, path),
        projected_bytes,
        projected_inodes,
    )
    .err()
    .map(|error| error.to_string())
}
