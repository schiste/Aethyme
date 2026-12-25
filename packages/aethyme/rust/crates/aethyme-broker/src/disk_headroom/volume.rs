//! Free bytes and inodes of the volume holding a path.

use super::*;

/// Free space on the filesystem holding `path`, or `None` when it cannot be
/// determined.
///
/// Unknown is not treated as low: refusing every gate because `statvfs` failed
/// would be worse than the problem, and the build's own errors remain the
/// fallback.
pub(crate) fn available_headroom(path: &std::path::Path) -> Option<DiskHeadroom> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: c_path is a valid NUL-terminated string that outlives the call,
    // and stat is fully initialised by the callee on success.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        Some(headroom_from_counts(
            stat.f_bavail as u64 * stat.f_frsize as u64,
            stat.f_files as u64,
            stat.f_favail as u64,
        ))
    }
}

/// Builds the reading from statvfs counts: a filesystem reporting zero
/// total inodes keeps no count, so its inode headroom is unknown.
pub(super) fn headroom_from_counts(
    bytes: u64,
    total_inodes: u64,
    available_inodes: u64,
) -> DiskHeadroom {
    DiskHeadroom {
        bytes,
        inodes: (total_inodes != 0).then_some(available_inodes),
    }
}

pub fn available_bytes(path: &std::path::Path) -> Option<u64> {
    available_headroom(path).map(|headroom| headroom.bytes)
}

/// The nearest existing ancestor carries the same filesystem as a missing
/// path that will eventually be created beneath it.
pub(crate) fn available_headroom_at_or_above(path: &std::path::Path) -> Option<DiskHeadroom> {
    path.ancestors()
        .filter(|ancestor| ancestor.exists())
        .find_map(available_headroom)
}
