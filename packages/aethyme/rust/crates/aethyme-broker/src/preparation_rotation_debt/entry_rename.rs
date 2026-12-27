//! Renaming without replacing.

use super::*;

pub(super) fn rename_noreplace(
    parent_fd: RawFd,
    from: &CStr,
    to_parent_fd: RawFd,
    to: &CStr,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    // SAFETY: both directory descriptors are live; from/to are NUL-terminated
    // single components and RENAME_EXCL prevents replacement of the target.
    let result = unsafe {
        libc::renameatx_np(
            parent_fd,
            from.as_ptr(),
            to_parent_fd,
            to.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    // SAFETY: `SYS_renameat2` receives the Linux renameat2 ABI arguments;
    // both directory descriptors are live, `from` and `to` are valid
    // NUL-terminated single components, and RENAME_NOREPLACE forbids replacing
    // an existing target. A syscall failure is returned below without fallback.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            parent_fd,
            from.as_ptr(),
            to_parent_fd,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
