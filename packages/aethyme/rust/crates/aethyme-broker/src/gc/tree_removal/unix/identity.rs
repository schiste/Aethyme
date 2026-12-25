//! Which filesystem and mount a directory is on.

use super::*;

pub(super) fn filesystem_identity(fd: RawFd) -> io::Result<Vec<u8>> {
    // SAFETY: `statfs` is a plain C struct and zero initialization is
    // valid; `fstatfs` writes the complete value on success.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a live directory descriptor and `stat` is writable.
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the initialized `f_fsid` field is an in-bounds byte region.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!(stat.f_fsid).cast::<u8>(),
            std::mem::size_of_val(&stat.f_fsid),
        )
    };
    Ok(bytes.to_vec())
}

#[cfg(target_os = "linux")]
pub(super) fn mount_identity(fd: RawFd) -> io::Result<Vec<u8>> {
    let empty_path = CString::new("").expect("empty path has no NUL");
    // SAFETY: `statx` is zero-initialized, `fd` is a live descriptor, and
    // the empty path with AT_EMPTY_PATH asks for the descriptor itself.
    let mut stat: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the duration of the syscall.
    let result = unsafe {
        libc::syscall(
            libc::SYS_statx,
            fd,
            empty_path.as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_MNT_ID,
            &mut stat,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    if stat.stx_mask & libc::STATX_MNT_ID == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kernel did not provide a mount identity for safe tree removal",
        ));
    }
    Ok(stat.stx_mnt_id.to_ne_bytes().to_vec())
}

#[cfg(target_os = "macos")]
pub(super) fn mount_identity(fd: RawFd) -> io::Result<Vec<u8>> {
    // f_fsid identifies the volume; f_mntonname distinguishes a second
    // mount of that volume from an ordinary child directory.
    // SAFETY: `statfs` is a plain C struct whose zeroed representation is
    // valid; `fstatfs` fills it before any field is read.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a live pinned directory descriptor and `stat` is
    // writable for the duration of the syscall.
    if unsafe { libc::fstatfs(fd, &mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful `fstatfs` fills `f_mntonname` as a NUL-terminated
    // fixed-size C string within the struct.
    let mountpoint = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) }.to_bytes();
    if mountpoint.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "filesystem did not provide a mountpoint identity",
        ));
    }
    Ok(mountpoint.to_vec())
}
