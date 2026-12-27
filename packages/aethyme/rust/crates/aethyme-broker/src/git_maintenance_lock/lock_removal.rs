//! Unlinking the lock that was reviewed.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn unlink_reviewed_lock(
    directory: &File,
    directory_path: &Path,
    expected_directory: &DirectoryIdentity,
    target: &Path,
    expected_file: &FileIdentity,
) -> Result<(), Refusal> {
    use std::os::fd::AsRawFd;

    if target.parent() != Some(directory_path)
        || target.file_name() != Some(std::ffi::OsStr::new(LOCK_FILE_NAME))
    {
        return Err(refusal(
            "target_path_changed",
            "the target is not the exact common-dir objects/maintenance.lock entry",
        ));
    }
    let (_, current_directory) = canonical_directory_identity(directory_path)
        .map_err(|message| refusal("objects_directory_changed", message))?;
    if &current_directory != expected_directory {
        return Err(refusal(
            "objects_directory_changed",
            "the canonical objects directory changed before unlink",
        ));
    }

    let name = CString::new(LOCK_FILE_NAME).expect("static file name has no NUL");
    let before = crate::resources::managed_storage_inventory::stat_at(
        directory.as_raw_fd(),
        &name,
        libc::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(|error| refusal("lock_changed_before_unlink", error.to_string()))?;
    if crate::resources::managed_storage_inventory::file_type(&before) != libc::S_IFREG {
        return Err(refusal(
            "lock_not_regular",
            "the exact lock entry became a symlink or special file; it was retained",
        ));
    }
    let opened = crate::resources::managed_storage_inventory::openat_regular(
        directory.as_raw_fd(),
        &name,
        target,
    )
    .map_err(|error| refusal("lock_changed_before_unlink", error.to_string()))?;
    let opened_identity = file_identity(&opened.metadata().map_err(|error| {
        refusal(
            "lock_metadata_unavailable",
            format!("cannot recheck the opened lock before unlink: {error}"),
        )
    })?);
    let named = crate::resources::managed_storage_inventory::stat_at(
        directory.as_raw_fd(),
        &name,
        libc::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(|error| refusal("lock_changed_before_unlink", error.to_string()))?;
    if &opened_identity != expected_file
        || !stat_matches_identity(&before, expected_file)
        || !stat_matches_identity(&named, expected_file)
    {
        return Err(refusal(
            "lock_replaced_before_unlink",
            "the exact maintenance-lock identity changed immediately before unlink; it was retained",
        ));
    }
    let (_, current_directory) = canonical_directory_identity(directory_path)
        .map_err(|message| refusal("objects_directory_changed", message))?;
    if &current_directory != expected_directory {
        return Err(refusal(
            "objects_directory_changed",
            "the objects directory changed immediately before unlink; the lock was retained",
        ));
    }
    // SAFETY: directory is a live descriptor for the reviewed objects directory;
    // name is NUL terminated and one fixed basename. unlinkat does not follow a
    // symlink at the leaf and cannot be redirected by a replaced parent path.
    if unsafe { libc::unlinkat(directory.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(refusal(
            "unlink_failed",
            format!(
                "the maintenance lock was not unlinked: {}",
                io::Error::last_os_error()
            ),
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn unlink_reviewed_lock(
    _directory: &File,
    _directory_path: &Path,
    _expected_directory: &DirectoryIdentity,
    _target: &Path,
    _expected_file: &FileIdentity,
) -> Result<(), Refusal> {
    Err(refusal(
        "unsupported_platform",
        "native stale-lock recovery is supported only on macOS and Linux",
    ))
}
