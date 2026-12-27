//! Removing and replacing files in a directory.

use super::*;

impl Dir {
    /// Remove the regular file `name` if it is still exactly `expected`.
    pub fn unlink_if(&self, name: &CString, expected: Stamp) -> io::Result<()> {
        let now = self.stamp(name)?;
        if now != expected {
            return Err(io::Error::other("file changed before removal"));
        }
        self.unlink(name)
    }

    /// Remove the entry `name` (never a directory).
    pub fn unlink(&self, name: &CString) -> io::Result<()> {
        // SAFETY: `self.fd` is an open directory descriptor and `name` a
        // valid NUL-terminated string; flag 0 refuses directories.
        check(unsafe { libc::unlinkat(self.fd.as_raw_fd(), name.as_ptr(), 0) }).map(|_| ())
    }

    /// Make the directory durable after an entry changed.
    pub fn sync(&self) -> io::Result<()> {
        full_sync(self.fd.as_raw_fd())
    }

    /// Atomically replace `to` with `from` (both in this directory).
    pub fn replace(&self, from: &CString, to: &CString) -> io::Result<()> {
        // SAFETY: both descriptors are this open directory and both names are
        // valid NUL-terminated strings; `renameat` never follows `to`.
        check(unsafe {
            libc::renameat(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                self.fd.as_raw_fd(),
                to.as_ptr(),
            )
        })
        .map(|_| ())
    }
}
