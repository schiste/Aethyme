//! Creating, linking and protecting files in a directory.

use super::*;

impl Dir {
    /// Create a new private (0600) temporary file named `<prefix>…<suffix>`.
    /// Never follows or replaces an existing entry.
    pub fn create_temp(&self, prefix: &str, suffix: &str) -> io::Result<TempFile<'_>> {
        for _ in 0..64 {
            let name = c_name(OsStr::new(&unique_name(prefix, suffix)))?;
            let mode: libc::c_uint = 0o600;
            // SAFETY: `self.fd` is an open directory descriptor and `name` a
            // valid NUL-terminated string; the mode argument is passed as the
            // variadic `c_uint` `openat` expects with O_CREAT.
            let fd = unsafe {
                libc::openat(
                    self.fd.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    mode,
                )
            };
            if fd < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(error);
            }
            // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // The umask may have narrowed it further, never widened it; make
            // it exactly 0600.
            // SAFETY: `fd` is an open descriptor owned by this function.
            check(unsafe { libc::fchmod(fd.as_raw_fd(), 0o600) })?;
            return Ok(TempFile {
                dir: self,
                name,
                file: File::from(fd),
                armed: true,
            });
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not find a free temporary name",
        ))
    }

    /// Hard-link `from` to a new unique name `<prefix>…<suffix>` and return
    /// that name. Never replaces an entry.
    pub fn link_unique(&self, from: &CString, prefix: &str, suffix: &str) -> io::Result<CString> {
        for _ in 0..64 {
            let name = c_name(OsStr::new(&unique_name(prefix, suffix)))?;
            match self.link_noclobber(from, &name) {
                Ok(()) => return Ok(name),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not find a free backup name",
        ))
    }

    /// Publish `from` as `to` with a hard link; fails with `AlreadyExists`
    /// rather than replace anything.
    pub fn link_noclobber(&self, from: &CString, to: &CString) -> io::Result<()> {
        // SAFETY: both descriptors are this open directory and both names are
        // valid NUL-terminated strings; flag 0 does not follow a link.
        check(unsafe {
            libc::linkat(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                self.fd.as_raw_fd(),
                to.as_ptr(),
                0,
            )
        })
        .map(|_| ())
    }

    /// Narrow the directory to 0700 when group or others may enter it.
    pub fn make_private(&self) -> io::Result<()> {
        let stat = fstat(&self.fd)?;
        if stat.st_mode & 0o077 != 0 {
            // SAFETY: `self.fd` is an open directory descriptor owned by `self`.
            check(unsafe { libc::fchmod(self.fd.as_raw_fd(), 0o700) })?;
        }
        Ok(())
    }
}
