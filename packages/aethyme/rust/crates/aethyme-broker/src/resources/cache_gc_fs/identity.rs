//! The identity of an open file.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn io_error(
    code: &'static str,
    path: &Path,
    error: impl fmt::Display,
) -> CacheGcFsError {
    CacheGcFsError::new(code, format!("{}: {error}", path.display()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn identity(stat: &libc::stat) -> CacheFsIdentity {
    CacheFsIdentity {
        device: fs::device_id(stat),
        inode: stat.st_ino,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn has_bounded_file_size(size: libc::off_t, max_bytes: usize) -> bool {
    usize::try_from(size).is_ok_and(|size| size <= max_bytes)
}
