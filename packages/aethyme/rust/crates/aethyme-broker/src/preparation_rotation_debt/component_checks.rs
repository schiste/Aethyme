//! Whether a component is still the expected object.

use super::*;

pub(super) fn ensure_component_identity(
    parent_fd: RawFd,
    name: &CStr,
    expected: FileIdentity,
) -> io::Result<()> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: parent_fd is a live directory descriptor; name is a valid
    // component and stat points to writable storage for fstatat's result.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fstatat returned success and initialized the complete structure.
    let stat = unsafe { stat.assume_init() };
    #[cfg(target_os = "linux")]
    let device = stat.st_dev;
    #[cfg(target_os = "macos")]
    let device = u64::try_from(stat.st_dev)
        .map_err(|_| invalid_record("negative device number in rotation witness"))?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG
        || stat.st_nlink != 1
        || stat.st_uid != current_effective_uid()
        || stat.st_mode & 0o077 != 0
        || device != expected.device
        || stat.st_ino != expected.inode
    {
        return Err(invalid_record("rotation witness identity changed"));
    }
    Ok(())
}
