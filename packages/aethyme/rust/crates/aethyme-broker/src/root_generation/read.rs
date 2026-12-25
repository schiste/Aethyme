//! Reading the generation token of a root.

use super::*;

/// Read the recorded generation from an already pinned root directory.
/// Returning `None` for absent, malformed, or unsupported xattrs is a
/// fail-closed result for automatic cleanup.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn read_fd(fd: std::os::fd::RawFd) -> Option<String> {
    let mut token = [0_u8; TOKEN_BYTES + 1];
    #[cfg(target_os = "linux")]
    // SAFETY: the caller supplies a live descriptor; the name and output
    // buffer are valid for the duration of the call.
    let result = unsafe {
        libc::fgetxattr(
            fd,
            XATTR_NAME.as_ptr(),
            token.as_mut_ptr().cast(),
            token.len(),
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: the caller supplies a live descriptor; the name and output
    // buffer are valid for the duration of the call.
    let result = unsafe {
        libc::fgetxattr(
            fd,
            XATTR_NAME.as_ptr(),
            token.as_mut_ptr().cast(),
            token.len(),
            0,
            0,
        )
    };
    (usize::try_from(result).ok()? == TOKEN_BYTES).then(|| sha256(&token[..TOKEN_BYTES]))
}

/// Read a generation marker and the identity of the directory descriptor it
/// was read from, so callers can bind both to one checkout root.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn read_path_with_identity(path: &Path) -> Option<(u64, u64, String)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    let directory = open_directory(path)?;
    let metadata = directory.metadata().ok()?;
    let digest = read_fd(directory.as_raw_fd())?;
    Some((metadata.dev(), metadata.ino(), digest))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn read_path_with_identity(_path: &Path) -> Option<(u64, u64, String)> {
    None
}
