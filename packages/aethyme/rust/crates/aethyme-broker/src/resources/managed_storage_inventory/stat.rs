//! File status, names and types.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn stat_at(
    parent: libc::c_int,
    name: &std::ffi::CStr,
    flags: libc::c_int,
) -> std::io::Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `parent` is an open directory descriptor, `name` is NUL
    // terminated, and `stat` points to writable uninitialized output storage.
    if unsafe { libc::fstatat(parent, name.as_ptr(), stat.as_mut_ptr(), flags) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: successful `fstatat` initialized the complete `libc::stat` value.
    Ok(unsafe { stat.assume_init() })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn fstat(fd: libc::c_int, path: &Path) -> Result<libc::stat, HostResourceError> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: `fd` is an open descriptor and `stat` points to writable
    // uninitialized output storage for the system call.
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } < 0 {
        return Err(io_failure(path));
    }
    // SAFETY: successful `fstat` initialized the complete `libc::stat` value.
    Ok(unsafe { stat.assume_init() })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn cstring_from_os(
    value: &std::ffi::OsStr,
) -> Result<std::ffi::CString, HostResourceError> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(value.as_bytes())
        .map_err(|_| scan_refusal("path component contained an invalid NUL"))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn file_type(stat: &libc::stat) -> libc::mode_t {
    stat.st_mode & libc::S_IFMT
}
