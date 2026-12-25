//! Opening directories as handles.

use super::*;

pub(super) fn open_cache_root(path: &Path) -> io::Result<File> {
    let directory = open_directory(path)?;
    if !is_owned_cache_directory(&directory.metadata()?) {
        return Err(invalid_record(
            "preparation cache root must be user-owned and not group/world-writable",
        ));
    }
    Ok(directory)
}

pub(super) fn open_directory(path: &Path) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| invalid_record("cache root path contains NUL"))?;
    // SAFETY: path is a live NUL-terminated CString and open returns a new fd.
    let fd = unsafe { libc::open(path.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by successful open above.
    let directory = unsafe { File::from_raw_fd(fd) };
    if !directory.metadata()?.is_dir() {
        return Err(invalid_record("cache root is not a directory"));
    }
    Ok(directory)
}

pub(super) fn open_directory_at(parent_fd: RawFd, name: &CStr) -> io::Result<File> {
    // SAFETY: parent_fd is a live directory fd and name is a NUL-terminated
    // single component. openat returns a new fd on success.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is the fresh descriptor returned by successful openat above.
    let directory = unsafe { File::from_raw_fd(fd) };
    if !directory.metadata()?.is_dir() {
        return Err(invalid_record("cache entry is not a directory"));
    }
    Ok(directory)
}
