//! Files and directories only their owner may use.

use super::*;

#[cfg(unix)]
pub(super) fn check_private(path: &Path) -> Result<(), CollaborationStateError> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::metadata(path).map_err(|source| io(path, source))?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    let mode = metadata.mode() & 0o7777;
    if metadata.uid() != me || mode & 0o077 != 0 {
        return Err(CollaborationStateError::InsecurePermissions {
            path: path.to_path_buf(),
            mode,
            owner: metadata.uid(),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn check_private(_path: &Path) -> Result<(), CollaborationStateError> {
    Ok(())
}

#[cfg(unix)]
pub(super) fn create_private_file(path: &Path) -> Result<(), CollaborationStateError> {
    use std::os::unix::fs::OpenOptionsExt;

    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(_) => Ok(()),
        // Another process created it first; its open applies the same mode.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(source) => Err(io(path, source)),
    }
}

#[cfg(not(unix))]
pub(super) fn create_private_file(_path: &Path) -> Result<(), CollaborationStateError> {
    Ok(())
}
