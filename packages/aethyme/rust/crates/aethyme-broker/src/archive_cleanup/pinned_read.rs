//! Reading the pending intent through pinned directories.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct IntentDirectoryBinding {
    pub(super) parent_fd: std::os::fd::RawFd,
    pub(super) name: std::ffi::CString,
    pub(super) device: u64,
    pub(super) inode: u64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct PinnedIntentDirectory {
    // Each descriptor is kept alive because the bindings below refer to it.
    pub(super) _directories: Vec<std::fs::File>,
    pub(super) bindings: Vec<IntentDirectoryBinding>,
    pub(super) directory_fd: std::os::fd::RawFd,
    pub(super) identity: (u64, u64),
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn read_pending_for_session_unix(
    main_root: &Path,
    session_id: i64,
    deadline: Instant,
) -> Result<Option<ArchiveCleanupIntent>, String> {
    use std::os::fd::FromRawFd;

    let Some(directory) = open_intent_directory(main_root, deadline)? else {
        return Ok(None);
    };
    let file_path = intent_path(&intent_directory(main_root), session_id)?;
    let file_name = file_path
        .file_name()
        .ok_or_else(|| "archive cleanup intent has no file name".to_owned())?;
    use std::os::unix::ffi::OsStrExt;
    let file_name = std::ffi::CString::new(file_name.as_bytes())
        .map_err(|_| "archive cleanup intent file name contains NUL".to_owned())?;

    check_deadline(deadline)?;
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // SAFETY: the directory descriptor is pinned and the file name is one
    // NUL-terminated component. O_NOFOLLOW prevents opening a symlink leaf.
    let fd = unsafe { libc::openat(directory.directory_fd, file_name.as_ptr(), flags) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            directory.ensure_binding()?;
            return Ok(None);
        }
        return Err(format!(
            "cannot safely open archive cleanup intent: {error}"
        ));
    }
    // SAFETY: `openat` returned a new owned descriptor.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let opened_metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect opened archive cleanup intent: {error}"))?;
    verify_intent_file_metadata(&opened_metadata)?;
    if opened_metadata.len() > MAX_INTENT_FILE_BYTES {
        return Err("archive cleanup intent exceeds its read byte bound".into());
    }
    directory.ensure_binding()?;

    let capacity = usize::try_from(opened_metadata.len())
        .map_err(|_| "archive cleanup intent size does not fit memory bounds".to_owned())?;
    let mut bytes = Vec::with_capacity(capacity);
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        check_deadline(deadline)?;
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("cannot read archive cleanup intent: {error}"))?;
        if count == 0 {
            break;
        }
        if bytes.len().saturating_add(count) > MAX_INTENT_FILE_BYTES as usize {
            return Err("archive cleanup intent grew beyond its read byte bound".into());
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    check_deadline(deadline)?;
    let after_read = file
        .metadata()
        .map_err(|error| format!("cannot recheck opened archive cleanup intent: {error}"))?;
    verify_intent_file_metadata(&after_read)?;
    if !same_file_snapshot(&opened_metadata, &after_read)
        || bytes.len() != capacity
        || !named_intent_matches(directory.directory_fd, &file_name, &after_read)?
    {
        return Err("archive cleanup intent changed while it was read".into());
    }
    directory.ensure_binding()?;
    let intent = ArchiveCleanupIntent::decode(&bytes)?;
    if intent.session_id != session_id {
        return Err("archive cleanup intent session identity does not match its file".into());
    }
    check_deadline(deadline)?;
    Ok(Some(intent))
}
