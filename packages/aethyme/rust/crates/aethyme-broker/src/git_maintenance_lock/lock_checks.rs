//! Looking at the lock file and proving it is gone.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn inspect_lock_file(directory: &File, path: &Path) -> Result<FileIdentity, Refusal> {
    use std::os::fd::AsRawFd;

    let name = CString::new(LOCK_FILE_NAME).expect("static file name has no NUL");
    let before = crate::resources::managed_storage_inventory::stat_at(
        directory.as_raw_fd(),
        &name,
        libc::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(|error| {
        refusal(
            if error.kind() == io::ErrorKind::NotFound {
                "lock_missing"
            } else {
                "lock_metadata_unavailable"
            },
            format!("cannot inspect the exact maintenance lock: {error}"),
        )
    })?;
    if crate::resources::managed_storage_inventory::file_type(&before) != libc::S_IFREG {
        return Err(refusal(
            "lock_not_regular",
            "the exact maintenance lock is not a regular, non-symlink file",
        ));
    }
    let opened = crate::resources::managed_storage_inventory::openat_regular(
        directory.as_raw_fd(),
        &name,
        path,
    )
    .map_err(|error| refusal("lock_open_refused", error.to_string()))?;
    let opened_metadata = opened.metadata().map_err(|error| {
        refusal(
            "lock_metadata_unavailable",
            format!("cannot inspect the opened maintenance lock: {error}"),
        )
    })?;
    let after = crate::resources::managed_storage_inventory::stat_at(
        directory.as_raw_fd(),
        &name,
        libc::AT_SYMLINK_NOFOLLOW,
    )
    .map_err(|error| {
        refusal(
            "lock_changed_during_inspection",
            format!("the maintenance lock changed while being inspected: {error}"),
        )
    })?;
    let identity = file_identity(&opened_metadata);
    if !opened_metadata.is_file()
        || !stat_matches_identity(&before, &identity)
        || !stat_matches_identity(&after, &identity)
    {
        return Err(refusal(
            "lock_changed_during_inspection",
            "the maintenance lock entry changed while being inspected",
        ));
    }
    Ok(identity)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn inspect_lock_file(_directory: &File, _path: &Path) -> Result<FileIdentity, Refusal> {
    Err(refusal(
        "unsupported_platform",
        "native stale-lock recovery is supported only on macOS and Linux",
    ))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn lock_entry_absent(directory: &File) -> Result<bool, Refusal> {
    use std::os::fd::AsRawFd;
    let name = CString::new(LOCK_FILE_NAME).expect("static file name has no NUL");
    match crate::resources::managed_storage_inventory::stat_at(
        directory.as_raw_fd(),
        &name,
        libc::AT_SYMLINK_NOFOLLOW,
    ) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(refusal(
            "post_unlink_verification_failed",
            format!("cannot verify the exact lock entry after unlink: {error}"),
        )),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn lock_entry_absent(_directory: &File) -> Result<bool, Refusal> {
    Err(refusal(
        "unsupported_platform",
        "native stale-lock recovery is supported only on macOS and Linux",
    ))
}
