//! The ownership marker and private directories.

use super::*;

fn uid() -> libc::uid_t {
    // SAFETY: `geteuid` has no preconditions.
    unsafe { libc::geteuid() }
}

/// Read the marker inside `container`, without following a link.
pub(super) fn marker_matches(container: RawFd) -> bool {
    let Ok(marker) = c_name(SCRATCH_MARKER) else {
        return false;
    };
    // SAFETY: `marker` is NUL-terminated and `container` is open.
    let Ok(fd) = checked(unsafe {
        libc::openat(
            container,
            marker.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    }) else {
        return false;
    };
    // SAFETY: `fd` was just opened and is owned here.
    let mut file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let mut content = String::new();
    std::io::Read::read_to_string(&mut file, &mut content).is_ok()
        && content == SCRATCH_MARKER_CONTENT
}

/// Write the marker into a container this call just created.
pub(super) fn write_marker(container: RawFd) -> Result<(), String> {
    let marker = c_name(SCRATCH_MARKER).map_err(|error| error.to_string())?;
    // SAFETY: `marker` is NUL-terminated and `container` is open.
    let fd = checked(unsafe {
        libc::openat(
            container,
            marker.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    })
    .map_err(|error| format!("cannot mark the scratch container: {error}"))?;
    // SAFETY: `fd` was just opened and is owned here.
    let mut file = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    std::io::Write::write_all(&mut file, SCRATCH_MARKER_CONTENT.as_bytes())
        .map_err(|error| format!("cannot mark the scratch container: {error}"))
}

/// Whether `stat` is a private directory owned by this user.
pub(super) fn private_directory(stat: &libc::stat) -> bool {
    is_directory(stat) && stat.st_uid == uid() && stat.st_mode & 0o077 == 0
}
