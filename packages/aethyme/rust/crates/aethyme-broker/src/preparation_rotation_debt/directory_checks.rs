//! Whether a directory holds only what it may.

use super::*;

pub(super) fn directory_is_empty_at(parent_fd: RawFd, name: &CStr) -> io::Result<bool> {
    let directory = open_directory_at(parent_fd, name)?;
    directory_is_empty(&directory)
}

pub(super) fn directory_is_empty(directory: &File) -> io::Result<bool> {
    directory_contains_only(directory, None)
}

/// Return true when the pinned directory has no entries except an optional
/// single known component. The directory stream is opened relative to the
/// retained descriptor so path replacement cannot redirect this check.
pub(super) fn directory_contains_only(
    directory: &File,
    allowed: Option<&CStr>,
) -> io::Result<bool> {
    let allowed = allowed.map(CStr::to_bytes).into_iter().collect::<Vec<_>>();
    directory_contains_only_names(directory, &allowed)
}

pub(super) fn preparation_root_contains_only_names(
    directory: &File,
    allowed: &[&[u8]],
    deadline: Instant,
) -> io::Result<bool> {
    if allowed.len() > PREPARATION_ROOT_MAX_ENTRIES {
        return Err(invalid_record(
            "preparation-cache root entry allowlist exceeds its bound",
        ));
    }
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is a live directory fd and dot is one component.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fdopendir takes ownership of the successfully opened fd.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and did not consume fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }
    let mut found = Vec::<Vec<u8>>::with_capacity(allowed.len());
    loop {
        if Instant::now() >= deadline {
            // SAFETY: stream is still live and is closed exactly once.
            unsafe { libc::closedir(stream) };
            return Err(deadline_error());
        }
        // SAFETY: errno is the current thread's writable error slot.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream is live and readdir returns storage owned by stream.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno is the current thread's readable error slot.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is live and is closed exactly once.
            let close_result = unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            if close_result != 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(true);
        }
        // SAFETY: d_name is NUL-terminated storage owned by the live stream.
        let entry_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if entry_name == b"." || entry_name == b".." {
            continue;
        }
        let finder_metadata_is_regular = entry_name != b".DS_Store"
            || matches!(
                stat_component(
                    directory.as_raw_fd(),
                    &component(".DS_Store").expect("constant is a valid component"),
                ),
                Ok(stat) if stat.st_mode & libc::S_IFMT == libc::S_IFREG
            );
        if found.len() >= allowed.len()
            || !allowed.contains(&entry_name)
            || !finder_metadata_is_regular
            || found.iter().any(|known| known.as_slice() == entry_name)
        {
            // SAFETY: stream is live and is closed exactly once.
            let close_result = unsafe { libc::closedir(stream) };
            if close_result != 0 {
                return Err(io::Error::last_os_error());
            }
            return Ok(false);
        }
        found.push(entry_name.to_vec());
    }
}
