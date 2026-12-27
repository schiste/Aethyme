//! Opening directories and files without following links.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn open_absolute_directory_nofollow(
    path: &Path,
) -> Result<std::os::fd::OwnedFd, HostResourceError> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::ffi::OsStrExt as _;

    let root = std::ffi::CString::new("/").expect("static path has no NUL");
    // SAFETY: `root` is a valid NUL-terminated path for this call; `open`
    // returns a new descriptor on success, which is adopted below.
    let raw = unsafe {
        libc::open(
            root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if raw < 0 {
        return Err(io_failure(Path::new("/")));
    }
    // SAFETY: `open` succeeded, so `raw` is a newly owned descriptor and is
    // transferred exactly once into `OwnedFd`.
    let mut current = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            if matches!(
                component,
                std::path::Component::RootDir | std::path::Component::CurDir
            ) {
                continue;
            }
            return Err(scan_refusal(
                "canonical parent contains an unexpected path component",
            ));
        };
        let name = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| scan_refusal("directory component contained an invalid NUL"))?;
        // SAFETY: `current` is a live directory descriptor and `name` is a
        // valid NUL-terminated component; `openat` returns a new descriptor.
        let next = unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if next < 0 {
            return Err(io_failure(path));
        }
        // SAFETY: `openat` succeeded, so `next` is a newly owned descriptor;
        // transferring it drops the previous parent descriptor exactly once.
        current = unsafe { std::os::fd::OwnedFd::from_raw_fd(next) };
    }
    Ok(current)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn openat_directory(
    parent: libc::c_int,
    name: &std::ffi::CStr,
    path: &Path,
) -> Result<std::os::fd::OwnedFd, HostResourceError> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: `parent` is a live directory descriptor and `name` is a valid
    // NUL-terminated entry name; `openat` returns a new descriptor.
    let raw = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if raw < 0 {
        return Err(io_failure(path));
    }
    // SAFETY: `openat` succeeded and returned a newly owned descriptor.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn openat_regular(
    parent: libc::c_int,
    name: &std::ffi::CStr,
    path: &Path,
) -> Result<std::fs::File, HostResourceError> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: `parent` is a live directory descriptor and `name` is a valid
    // NUL-terminated entry name; `openat` returns a new descriptor.
    let raw = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        return Err(io_failure(path));
    }
    // SAFETY: `openat` succeeded and returned a newly owned descriptor.
    Ok(unsafe { std::fs::File::from_raw_fd(raw) })
}
