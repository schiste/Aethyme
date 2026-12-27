//! Free space for one path, honouring the simulated values.

use super::*;

/// Free space for a headroom decision about `path`, made on behalf of the
/// repository whose checkout is `repository`.
///
/// Every broker decision -- admitting a gate, the status headroom row, a
/// configured worktree root's floor, the sweep's urgency -- reads through
/// here, so a simulated reading reaches all of them or none.
pub(crate) fn available_bytes_for(
    repository: &std::path::Path,
    path: &std::path::Path,
) -> Option<u64> {
    simulated_available_bytes(repository).or_else(|| available_bytes(path))
}

/// [`available_bytes_at_or_above`] behind the same test seam as
pub(crate) fn available_headroom_for(
    repository: &std::path::Path,
    path: &std::path::Path,
) -> Option<DiskHeadroom> {
    let measured = available_headroom(path);
    let bytes =
        simulated_available_bytes(repository).or_else(|| measured.map(|value| value.bytes))?;
    let inodes =
        simulated_available_inodes(repository).or_else(|| measured.and_then(|value| value.inodes));
    Some(DiskHeadroom { bytes, inodes })
}

pub(crate) fn available_headroom_at_or_above_for(
    repository: &std::path::Path,
    path: &std::path::Path,
) -> Option<DiskHeadroom> {
    let measured = available_headroom_at_or_above(path);
    let bytes =
        simulated_available_bytes(repository).or_else(|| measured.map(|value| value.bytes))?;
    let inodes =
        simulated_available_inodes(repository).or_else(|| measured.and_then(|value| value.inodes));
    Some(DiskHeadroom { bytes, inodes })
}
