//! The client side of the daemon socket.

use super::*;

pub(super) fn acquire_shared_update_lock(managed_root: &Path) -> Result<RuntimeUpdateLock, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(lock) = RuntimeUpdateLock::try_shared(managed_root)
            .map_err(|error| format!("acquire managed runtime shared update lock: {error}"))?
        {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "managed runtime update is still in progress at {}; retry after it finishes",
                managed_root.join(RUNTIME_UPDATE_LOCK_FILENAME).display()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub(super) fn validate_update_lock_file(path: &Path, opened: &File) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let named = fs::symlink_metadata(path)?;
    let metadata = opened.metadata()?;
    // SAFETY: `geteuid` has no preconditions and only reads this process's effective UID.
    let uid = unsafe { libc::geteuid() };
    if !named.is_file()
        || !metadata.is_file()
        || named.dev() != metadata.dev()
        || named.ino() != metadata.ino()
        || named.nlink() != 1
        || metadata.nlink() != 1
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
        || fs::canonicalize(path)? != path
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "managed runtime update lock is not a protected unique file",
        ));
    }
    Ok(())
}
