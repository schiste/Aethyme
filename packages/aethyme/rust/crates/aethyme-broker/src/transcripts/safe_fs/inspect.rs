//! Looking at and opening the files of a directory.

use super::*;

impl Dir {
    /// The entry's identity, without following a link. Refuses anything
    /// but a regular file on the root's device.
    pub fn stamp(&self, name: &CString) -> io::Result<Stamp> {
        // SAFETY: an all-zero `stat` is a valid value for this plain C struct.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `self.fd` is an open directory descriptor, `name` a valid
        // NUL-terminated string and `stat` writable memory of the right size.
        check(unsafe {
            libc::fstatat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        if !is_regular(&stat) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        if stat.st_dev as u64 != self.device {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "file is on another device",
            ));
        }
        Ok(Stamp::of(&stat))
    }

    /// Whether an entry of any kind exists under `name`.
    pub fn exists(&self, name: &CString) -> io::Result<bool> {
        // SAFETY: as in `stamp`.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: as in `stamp`.
        let result = unsafe {
            libc::fstatat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result == 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            Ok(false)
        } else {
            Err(error)
        }
    }

    /// Open a regular file for reading without following a link, and
    /// return it with its identity.
    pub fn open_read(&self, name: &CString) -> io::Result<(File, Stamp)> {
        // SAFETY: `self.fd` is an open directory descriptor and `name` a
        // valid NUL-terminated string; a non-negative result is owned below.
        let fd = check(unsafe {
            libc::openat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let stat = fstat(&fd)?;
        if !is_regular(&stat) || stat.st_dev as u64 != self.device {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file on the root's device",
            ));
        }
        Ok((File::from(fd), Stamp::of(&stat)))
    }

    /// Open an existing regular file for appending, without following a
    /// link.
    pub fn open_append(&self, name: &CString) -> io::Result<File> {
        // SAFETY: `self.fd` is an open directory descriptor and `name` a
        // valid NUL-terminated string; a non-negative result is owned below.
        let fd = check(unsafe {
            libc::openat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_APPEND | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
        // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let stat = fstat(&fd)?;
        if !is_regular(&stat) || stat.st_dev as u64 != self.device {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file on the root's device",
            ));
        }
        Ok(File::from(fd))
    }
}
