//! Scanning directory names through a handle.

use super::*;

pub(super) fn directory_contains_only_names(
    directory: &File,
    allowed: &[&[u8]],
) -> io::Result<bool> {
    let dot = CString::new(".").expect("constant is a valid C string");
    // SAFETY: directory is a live directory descriptor and dot is a single
    // NUL-terminated component. openat returns an independent descriptor.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), dot.as_ptr(), DIRECTORY_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a readable directory descriptor transferred from File;
    // fdopendir owns it on success.
    let stream = unsafe { libc::fdopendir(fd) };
    if stream.is_null() {
        let error = io::Error::last_os_error();
        // SAFETY: fdopendir failed and therefore did not consume fd.
        unsafe { libc::close(fd) };
        return Err(error);
    }
    loop {
        // SAFETY: the returned errno pointer is thread-local and writable.
        unsafe { *directory_errno_location() = 0 };
        // SAFETY: stream is the live DIR* returned by fdopendir and is closed
        // only after this entry has been consumed.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            // SAFETY: errno pointer is thread-local and readable on this thread.
            let errno = unsafe { *directory_errno_location() };
            // SAFETY: stream is the live DIR* returned by fdopendir and is
            // closed exactly once here.
            unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            return Ok(true);
        }
        // SAFETY: entry points into stream-owned readdir storage and d_name is
        // NUL-terminated; the bytes are copied/inspected before the next call.
        let entry_name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if entry_name != b"." && entry_name != b".." && !allowed.contains(&entry_name) {
            // SAFETY: stream is the live DIR* returned by fdopendir and is
            // closed exactly once here.
            unsafe { libc::closedir(stream) };
            return Ok(false);
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn directory_errno_location() -> *mut libc::c_int {
    // SAFETY: libc returns the current thread's errno slot.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
pub(super) fn directory_errno_location() -> *mut libc::c_int {
    // SAFETY: libc returns the current thread's errno slot.
    unsafe { libc::__error() }
}
