//! A descriptor directory stream.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct SharedCacheDirectoryStream(pub(super) *mut libc::DIR);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl SharedCacheDirectoryStream {
    pub(super) fn from_owned_fd(fd: libc::c_int, path: &Path) -> Result<Self, PreparationError> {
        // SAFETY: fd is an open directory descriptor and ownership transfers to
        // fdopendir on success. The stream is closed by Drop.
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let source = std::io::Error::last_os_error();
            // SAFETY: fdopendir failed, so it did not take ownership of fd.
            unsafe { libc::close(fd) };
            return Err(shared_cache_scan_io_refusal(path, &source));
        }
        Ok(Self(stream))
    }

    pub(super) fn fd(&self, path: &Path) -> Result<libc::c_int, PreparationError> {
        // SAFETY: self owns a live DIR stream until Drop.
        let fd = unsafe { libc::dirfd(self.0) };
        if fd < 0 {
            return Err(shared_cache_scan_io_refusal(
                path,
                &std::io::Error::last_os_error(),
            ));
        }
        Ok(fd)
    }

    pub(super) fn next_name(&mut self, path: &Path) -> Result<Option<CString>, PreparationError> {
        // readdir reports end-of-directory and errors with the same null
        // pointer, so clear errno before each call and inspect it afterwards.
        // SAFETY: the platform-specific errno accessor points to this thread's
        // errno slot.
        unsafe { *shared_cache_errno_location() = 0 };
        // SAFETY: self owns a live DIR stream; readdir's pointer is copied
        // before another call can invalidate it.
        let entry = unsafe { libc::readdir(self.0) };
        if entry.is_null() {
            // SAFETY: errno was initialized above and readdir ran on this
            // thread.
            let errno = unsafe { *shared_cache_errno_location() };
            if errno == 0 {
                return Ok(None);
            }
            return Err(shared_cache_scan_io_refusal(
                path,
                &std::io::Error::from_raw_os_error(errno),
            ));
        }
        // SAFETY: POSIX dirent::d_name is a NUL-terminated name valid until
        // the next readdir call. CString copies the bytes now.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        CString::new(name)
            .map(Some)
            .map_err(|_| shared_cache_scan_refusal(path, "directory entry name is invalid"))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for SharedCacheDirectoryStream {
    fn drop(&mut self) {
        // SAFETY: this stream uniquely owns the DIR pointer from fdopendir.
        unsafe { libc::closedir(self.0) };
    }
}
