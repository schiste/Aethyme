//! Opening a trash and classifying why not.

use super::*;

/// Open the trash of `pool`, creating it fresh (mode 0700, with the marker)
/// when it does not exist. An existing one is used only when it is a real
/// directory (no symlink is followed), owned by this user, closed to group
/// and others, and holds the broker's marker.
pub(crate) fn open_trash(pool: &Path) -> Result<TrashDir, String> {
    open_trash_classified(pool).map_err(|error| error.message)
}

/// [`open_trash`], keeping why it refused as a cause.
pub(crate) fn open_trash_classified(pool: &Path) -> Result<TrashDir, TrashOpenError> {
    let pool_fd = open_dir_nofollow(pool).map_err(|error| {
        TrashOpenError::io(&format!("cannot open the pool {}", pool.display()), &error)
    })?;
    let name = c_name(TRASH_DIR).map_err(|error| TrashOpenError::io("bad name", &error))?;
    // SAFETY: `name` is NUL-terminated and `pool_fd` is open.
    let created = match checked(unsafe { libc::mkdirat(pool_fd.as_raw_fd(), name.as_ptr(), 0o700) })
    {
        Ok(_) => true,
        Err(error) if error.raw_os_error() == Some(libc::EEXIST) => false,
        Err(error) => return Err(TrashOpenError::io("cannot create the trash", &error)),
    };
    let trash_fd = openat_dir_nofollow(pool_fd.as_raw_fd(), TRASH_DIR)
        .map_err(|error| TrashOpenError::io("the trash is not a real directory", &error))?;
    let stat = fstat(trash_fd.as_raw_fd())
        .map_err(|error| TrashOpenError::io("cannot inspect the trash", &error))?;
    // SAFETY: `geteuid` has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if !is_directory(&stat) || stat.st_uid != uid || stat.st_mode & 0o077 != 0 {
        return Err(TrashOpenError {
            message: "the trash is not a private directory owned by this user".into(),
            cause: "not_private",
        });
    }
    let marker = c_name(TRASH_MARKER).map_err(|error| TrashOpenError::io("bad name", &error))?;
    if created {
        // SAFETY: `marker` is NUL-terminated and `trash_fd` is open.
        let fd = checked(unsafe {
            libc::openat(
                trash_fd.as_raw_fd(),
                marker.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        })
        .map_err(|error| TrashOpenError::io("cannot mark the trash", &error))?;
        // SAFETY: `fd` was just opened and is owned here.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        std::io::Write::write_all(&mut file, TRASH_MARKER_CONTENT.as_bytes())
            .map_err(|error| TrashOpenError::io("cannot mark the trash", &error))?;
    } else {
        // SAFETY: as above, read-only.
        let fd = checked(unsafe {
            libc::openat(
                trash_fd.as_raw_fd(),
                marker.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })
        .map_err(|error| TrashOpenError {
            message: "the trash directory lacks the broker's marker".to_string(),
            cause: if error.raw_os_error() == Some(libc::ENOENT) {
                "foreign_marker"
            } else {
                errno_cause(&error)
            },
        })?;
        // SAFETY: `fd` was just opened and is owned here.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut content = String::new();
        std::io::Read::read_to_string(&mut file, &mut content)
            .map_err(|error| TrashOpenError::io("cannot read the trash marker", &error))?;
        if content != TRASH_MARKER_CONTENT {
            return Err(TrashOpenError {
                message: "the trash directory's marker is not the broker's".into(),
                cause: "foreign_marker",
            });
        }
    }
    Ok(TrashDir {
        pool: pool_fd,
        trash: trash_fd,
        path: pool.join(TRASH_DIR),
    })
}
