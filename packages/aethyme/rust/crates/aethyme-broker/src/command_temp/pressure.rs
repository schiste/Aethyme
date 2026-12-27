//! When finished runs should be retired.

use super::*;

/// Whether a run finished past a threshold since the last call.
pub(crate) fn take_retirement_wanted() -> bool {
    RETIREMENT_WANTED.swap(false, Ordering::AcqRel)
}

/// Whether `headroom` (free bytes and inodes on the scratch's volume) is
/// below what a gate needs to start, by the classifier the storage sweeps
/// use. Unknown headroom is not pressure.
pub(crate) fn pressured(headroom: Option<crate::disk_headroom::DiskHeadroom>) -> bool {
    pressured_counts(
        headroom.map(|headroom| headroom.bytes),
        headroom.and_then(|headroom| headroom.inodes),
    )
}

/// [`pressured`] from counts already read (a gate's own reading).
pub(crate) fn pressured_counts(bytes: Option<u64>, inodes: Option<u64>) -> bool {
    crate::disk_headroom::sweep_urgency_with_inodes(
        bytes,
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
        inodes,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    ) == crate::disk_headroom::SweepUrgency::Pressured
}
