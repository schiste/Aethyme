//! Reading a directory through its handle.

use super::*;

pub(super) struct DirectoryEntries(pub(super) *mut libc::DIR);

impl DirectoryEntries {
    pub(super) fn open(fd: RawFd) -> io::Result<Self> {
        // Open `.` relative to the pinned directory to get a fresh file
        // description and directory offset. `dup` would share the old
        // offset, preventing a retry from seeing entries added meanwhile.
        let dot = CString::new(".").expect("dot has no NUL");
        // SAFETY: `fd` is a live directory descriptor and `dot` is a
        // NUL-terminated component. These flags open that directory itself
        // without following a symlink.
        let duplicate = unsafe {
            libc::openat(
                fd,
                dot.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )
        };
        if duplicate < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `duplicate` is a fresh owned descriptor opened on `.`.
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = io::Error::last_os_error();
            // SAFETY: `fdopendir` did not take ownership on failure.
            unsafe { libc::close(duplicate) };
            return Err(error);
        }
        Ok(Self(stream))
    }

    #[cfg(test)]
    pub(super) fn next_name(&mut self) -> io::Result<Option<OsString>> {
        Ok(self.next_entry()?.map(|(name, _)| name))
    }

    /// The next name and its listing type (`d_type`).
    pub(super) fn next_entry(&mut self) -> io::Result<Option<(OsString, ListedKind)>> {
        reset_errno();
        // SAFETY: `self.0` is an open `DIR*` owned by this object. The
        // returned entry is copied before the next `readdir` call.
        let entry = unsafe { libc::readdir(self.0) };
        if entry.is_null() {
            let errno = current_errno();
            return if errno == 0 {
                Ok(None)
            } else {
                Err(io::Error::from_raw_os_error(errno))
            };
        }
        // SAFETY: `d_name` is NUL-terminated by `readdir` and remains valid
        // until the next call; bytes are copied into owned storage here.
        let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_bytes()
            .to_vec();
        // SAFETY: `entry` is the non-null entry `readdir` just returned.
        let d_type = unsafe { (*entry).d_type };
        Ok(Some((OsString::from_vec(bytes), listed_kind(d_type))))
    }
}

impl Drop for DirectoryEntries {
    fn drop(&mut self) {
        // SAFETY: `fdopendir` returned this owned stream exactly once.
        unsafe { libc::closedir(self.0) };
    }
}
