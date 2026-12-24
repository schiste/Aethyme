//! Volume pressure and free space.

use super::*;

/// Whether the volume holding `path` is below the broker's free-space or
/// free-inode reserve.
pub(crate) fn volume_under_pressure(path: &Path) -> bool {
    crate::disk_headroom::available_headroom(path).is_some_and(|headroom| {
        crate::disk_headroom::refusal_with_headroom(
            Some(headroom.bytes),
            headroom.inodes,
            crate::DEFAULT_GATE_HEADROOM_BYTES,
            crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
        )
        .is_some()
    })
}

/// Free bytes on the volume holding `path`, or `None` when unknown.
pub(crate) fn volume_free_bytes(path: &Path) -> Option<u64> {
    crate::disk_headroom::available_headroom(path).map(|headroom| headroom.bytes)
}

/// The free-space drop between two readings; `None` when either is unknown.
pub(crate) fn allocated_between(before: Option<u64>, after: Option<u64>) -> Option<u64> {
    Some(before?.saturating_sub(after?))
}
