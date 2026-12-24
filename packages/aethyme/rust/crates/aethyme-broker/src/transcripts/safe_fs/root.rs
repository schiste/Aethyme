//! Opening a root directory and naming what is inside it.

use super::*;

pub(super) fn open_directory_at(parent: libc::c_int, name: &CString) -> io::Result<OwnedFd> {
    // SAFETY: `name` is a valid NUL-terminated string and `parent` is an open
    // directory descriptor (or AT_FDCWD); the returned descriptor, when
    // non-negative, is owned by the `OwnedFd` built from it.
    let fd = check(unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    })?;
    // SAFETY: `fd` was just returned by `openat` and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

impl Root {
    /// Validate `path` as a root: an existing directory, not a symbolic
    /// link, owned by the current user.
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_resolved(path, path)
    }

    /// [`Self::open`] on `opened`, the target the caller resolved `path` (a
    /// symbolic link) to, with paths below the root still named from `path`.
    /// Everything beneath stays confined exactly as for any other root.
    /// The opened directory must still be the one `path` names, and a
    /// volume that ignores ownership is refused: there the owner check
    /// proves nothing, and such file systems (exFAT, FAT) lack the hard
    /// links publication needs.
    pub fn open_resolved(path: &Path, opened: &Path) -> io::Result<Self> {
        let name = c_name(opened.as_os_str())?;
        let fd = open_directory_at(libc::AT_FDCWD, &name).map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                io::Error::new(io::ErrorKind::InvalidInput, "root is a symbolic link")
            } else {
                error
            }
        })?;
        let stat = fstat(&fd)?;
        if !is_dir(&stat) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "root is not a directory",
            ));
        }
        if stat.st_uid != current_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "root is not owned by the current user",
            ));
        }
        if opened != path {
            use std::os::unix::fs::MetadataExt as _;
            let named = std::fs::metadata(path)?;
            if named.dev() != stat.st_dev as u64 || named.ino() != stat.st_ino as u64 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "root changed while it was opened",
                ));
            }
            #[cfg(target_os = "macos")]
            {
                // SAFETY: an all-zero `statfs` is a valid value for this
                // plain C struct, and `fstatfs` only writes into it.
                let mut volume: libc::statfs = unsafe { std::mem::zeroed() };
                // SAFETY: `fd` is an open descriptor and `volume` writable
                // memory of the right size.
                check(unsafe { libc::fstatfs(fd.as_raw_fd(), &mut volume) })?;
                if volume.f_flags & (libc::MNT_IGNORE_OWNERSHIP as u32) != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "root is on a volume that ignores ownership",
                    ));
                }
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            device: stat.st_dev as u64,
            fd,
        })
    }

    /// Whether `path` lies beneath this root (lexically).
    pub fn contains(&self, path: &Path) -> bool {
        path.strip_prefix(&self.path)
            .is_ok_and(|relative| relative.components().next().is_some())
    }
}
