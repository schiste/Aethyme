//! Stat calls relative to an open orphan directory.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn stat_at(
    parent_fd: RawFd,
    name: &CString,
) -> std::io::Result<Option<OrphanFsMetadata>> {
    // SAFETY: libc::stat is a plain C output structure with integer and fixed
    // array fields; all-zero is a valid initial buffer for fstatat.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `parent_fd` is held open by the caller and `name` is one
    // NUL-terminated component. `AT_SYMLINK_NOFOLLOW` inspects the leaf itself.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        return if error.kind() == std::io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        };
    }
    #[cfg(target_os = "linux")]
    let device = stat.st_dev as u64;
    #[cfg(target_os = "macos")]
    let device = u64::try_from(stat.st_dev).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "negative device number")
    })?;
    Ok(Some(OrphanFsMetadata {
        device,
        inode: stat.st_ino as u64,
        mode: stat.st_mode as u32,
        size: u64::try_from(stat.st_size).unwrap_or(0),
    }))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn c_name(name: &std::ffi::OsStr) -> std::io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL path component"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn filesystem_identity(fd: RawFd) -> std::io::Result<Vec<u8>> {
    // SAFETY: libc::statfs is a plain C output structure with integer and
    // fixed array fields; all-zero is a valid initial buffer for fstatfs.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a live directory descriptor and `stat` is writable.
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: successful `fstatfs` initialized the fixed-size `f_fsid` field.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!(stat.f_fsid).cast::<u8>(),
            std::mem::size_of_val(&stat.f_fsid),
        )
    };
    Ok(bytes.to_vec())
}
