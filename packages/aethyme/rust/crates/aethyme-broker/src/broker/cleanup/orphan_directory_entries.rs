//! An open directory stream over orphan residue.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl OrphanDirectoryEntries {
    pub(super) fn open(fd: RawFd) -> std::io::Result<Self> {
        let dot = CString::new(".").expect("dot has no NUL");
        // SAFETY: `fd` is a live directory descriptor and opening `.` creates
        // an independent directory offset without following a path component.
        let duplicate = unsafe {
            libc::openat(
                fd,
                dot.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )
        };
        if duplicate < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `duplicate` is a fresh descriptor whose ownership transfers
        // to `fdopendir` on success.
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            // SAFETY: `fdopendir` did not take ownership when it failed.
            unsafe { libc::close(duplicate) };
            return Err(error);
        }
        Ok(Self(stream))
    }

    pub(super) fn next_name(&mut self) -> std::io::Result<Option<OsString>> {
        reset_errno();
        // SAFETY: `self.0` is a live DIR stream owned by this value.
        let entry = unsafe { libc::readdir(self.0) };
        if entry.is_null() {
            let errno = current_errno();
            return if errno == 0 {
                Ok(None)
            } else {
                Err(std::io::Error::from_raw_os_error(errno))
            };
        }
        // SAFETY: `d_name` is NUL-terminated and remains valid until the next
        // `readdir`; copy its bytes before returning.
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_bytes()
            .to_vec();
        Ok(Some(OsString::from_vec(bytes)))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for OrphanDirectoryEntries {
    fn drop(&mut self) {
        // SAFETY: this value owns the DIR stream returned by fdopendir.
        unsafe { libc::closedir(self.0) };
    }
}
