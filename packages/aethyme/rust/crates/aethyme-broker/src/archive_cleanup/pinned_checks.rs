//! Whether names still match the objects that were opened.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn named_directory_matches(binding: &IntentDirectoryBinding) -> Result<bool, String> {
    // SAFETY: zero is a valid representation for the integer fields in libc::stat;
    // fstatat fills this output buffer before any field is read.
    let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
    // SAFETY: the parent descriptor is pinned, the name is one component, and
    // `stat` is a writable output buffer. AT_SYMLINK_NOFOLLOW inspects the leaf.
    if unsafe {
        libc::fstatat(
            binding.parent_fd,
            binding.name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(false);
        }
        return Err(format!(
            "cannot recheck archive cleanup intent directory: {error}"
        ));
    }
    let device = intent_stat_device(&stat)?;
    Ok(device == binding.device
        && stat.st_ino as u64 == binding.inode
        && ((stat.st_mode & libc::S_IFMT) == libc::S_IFDIR))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn named_intent_matches(
    parent_fd: std::os::fd::RawFd,
    name: &std::ffi::CString,
    opened: &fs::Metadata,
) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: zero is a valid representation for the integer fields in libc::stat;
    // fstatat fills this output buffer before any field is read.
    let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
    // SAFETY: `parent_fd` is pinned, `name` is one component, and `stat` is a
    // writable output buffer. AT_SYMLINK_NOFOLLOW refuses a replacement link.
    if unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            &mut stat,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            return Ok(false);
        }
        return Err(format!(
            "cannot recheck archive cleanup intent name: {error}"
        ));
    }
    Ok(intent_stat_device(&stat)? == opened.dev()
        && stat.st_ino as u64 == opened.ino()
        && intent_stat_mode(&stat) == opened.mode()
        && u64::try_from(stat.st_size).ok() == Some(opened.len()))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn verify_intent_file_metadata(metadata: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err("archive cleanup intent is not a single-link regular file".into());
    }
    verify_owned_private(metadata)
}
