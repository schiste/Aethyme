//! An entry's metadata through its parent handle.

use super::*;

pub(super) struct EntryMetadata {
    pub(super) identity: TreeObjectIdentity,
    pub(super) is_directory: bool,
    pub(super) is_regular: bool,
    pub(super) is_symlink: bool,
    pub(super) logical_bytes: u64,
}

pub(super) fn stat_at(parent_fd: RawFd, name: &CString) -> io::Result<Option<EntryMetadata>> {
    // SAFETY: `stat` is initialized by `fstatat`; `name` is NUL-terminated,
    // and `AT_SYMLINK_NOFOLLOW` requests metadata for the entry itself.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for this call and the flags prevent
    // following a symlink at `name`.
    let result = unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error);
    }
    let mode = stat.st_mode;
    #[cfg(target_os = "linux")]
    let device = stat.st_dev;
    #[cfg(target_os = "macos")]
    let device = u64::try_from(stat.st_dev).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "negative device number in stat result",
        )
    })?;
    Ok(Some(EntryMetadata {
        identity: TreeObjectIdentity {
            device,
            inode: stat.st_ino,
        },
        is_directory: mode & libc::S_IFMT == libc::S_IFDIR,
        is_regular: mode & libc::S_IFMT == libc::S_IFREG,
        is_symlink: mode & libc::S_IFMT == libc::S_IFLNK,
        logical_bytes: u64::try_from(stat.st_size).unwrap_or(0),
    }))
}
