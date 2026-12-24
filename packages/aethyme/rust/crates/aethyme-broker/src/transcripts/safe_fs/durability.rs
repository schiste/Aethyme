//! Syncing a file all the way to the disk.

use super::*;

/// How many full syncs fell back to `fsync` in this process so far.
pub(crate) fn full_sync_fallbacks() -> u64 {
    FULL_SYNC_FALLBACKS.load(Ordering::Relaxed)
}

/// Flush a file or directory to stable storage. On macOS `fsync` leaves
/// data in the drive's cache, so `fcntl(F_FULLFSYNC)` is used, falling back
/// to `fsync` (and counting it) only when the file system refuses it with
/// ENOTSUP or EINVAL. Any other failure is returned.
pub(crate) fn full_sync(fd: libc::c_int) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: `fd` is an open descriptor for the duration of the call;
        // F_FULLFSYNC takes no further argument.
        let result = unsafe { libc::fcntl(fd, libc::F_FULLFSYNC) };
        if result != -1 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(libc::ENOTSUP) | Some(libc::EINVAL)
        ) {
            return Err(error);
        }
        FULL_SYNC_FALLBACKS.fetch_add(1, Ordering::Relaxed);
    }
    // SAFETY: `fd` is an open descriptor for the duration of the call.
    check(unsafe { libc::fsync(fd) }).map(|_| ())
}
