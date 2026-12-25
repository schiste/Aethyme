//! Writing and reading intent files within a deadline.

use super::*;

/// Publish once; an existing file, directory, or symlink is never replaced.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "The production archive cleanup producer is staged separately; tests validate this contract."
    )
)]
pub(crate) fn write_new(
    path: &Path,
    intent: &ArchiveCleanupIntent,
) -> Result<(), IntentWriteError> {
    let bytes = intent.encode().map_err(IntentWriteError::Invalid)?;
    verify_private_parent(path).map_err(IntentWriteError::Io)?;
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(IntentWriteError::Existing),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(IntentWriteError::Io(error.to_string())),
    }
    match write_synced_if_absent(path, &bytes) {
        Ok(true) => Ok(()),
        Ok(false) => Err(IntentWriteError::Existing),
        Err(error) => Err(IntentWriteError::Io(error.to_string())),
    }
}

/// Read a bounded, owner-owned regular intent file without following links.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "The production archive cleanup recovery consumer is staged separately; tests validate this contract."
    )
)]
pub(crate) fn read_bounded(path: &Path, deadline: Instant) -> Result<ArchiveCleanupIntent, String> {
    check_deadline(deadline)?;
    verify_private_parent(path)?;
    let path_metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("cannot inspect archive cleanup intent: {error}"))?;
    if !path_metadata.is_file() || path_metadata.file_type().is_symlink() {
        return Err("archive cleanup intent is not a regular file".into());
    }
    verify_owned_private(&path_metadata)?;
    if path_metadata.len() > MAX_INTENT_FILE_BYTES {
        return Err("archive cleanup intent exceeds its read byte bound".into());
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        return Err("archive cleanup intent reads require no-follow file support".into());
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("cannot safely open archive cleanup intent: {error}"))?;
    let opened_metadata = file
        .metadata()
        .map_err(|error| format!("cannot inspect opened archive cleanup intent: {error}"))?;
    if !opened_metadata.is_file() || !same_file_snapshot(&path_metadata, &opened_metadata) {
        return Err("archive cleanup intent changed while it was opened".into());
    }
    verify_owned_private(&opened_metadata)?;

    let capacity = usize::try_from(opened_metadata.len())
        .map_err(|_| "archive cleanup intent size does not fit memory bounds".to_owned())?;
    let mut bytes = Vec::with_capacity(capacity);
    let mut buffer = [0u8; 64 * 1024];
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
        .map_err(|error| format!("cannot recheck archive cleanup intent: {error}"))?;
    if bytes.len() != capacity || !same_file_snapshot(&opened_metadata, &after_read) {
        return Err("archive cleanup intent changed while it was read".into());
    }
    let intent = ArchiveCleanupIntent::decode(&bytes)?;
    check_deadline(deadline)?;
    Ok(intent)
}

pub(super) fn check_deadline(deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        Err("archive cleanup intent inspection exceeded its time budget".into())
    } else {
        Ok(())
    }
}
