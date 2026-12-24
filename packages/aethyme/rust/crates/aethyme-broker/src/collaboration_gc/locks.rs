//! The archive lock and its files.

use super::*;

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The lock every archive user shares and reclamation takes exclusively.
pub(crate) fn lock_path(store: &CollaborationStore) -> PathBuf {
    store.project_dir().join("spool/gc.lock")
}

pub(super) fn open_archive_lock(store: &CollaborationStore) -> std::io::Result<std::fs::File> {
    let path = lock_path(store);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        crate::host_state::protect_host_state_path(parent, true)?;
    }
    open_lock_file(&path)
}

pub(super) fn open_existing_archive_lock_read_only(
    store: &CollaborationStore,
) -> std::io::Result<std::fs::File> {
    let path = lock_path(store);
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("archive lock has no parent directory"))?;
    let metadata = std::fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "archive lock directory {} is not a real directory",
                parent.display()
            ),
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("archive lock {} is not a regular file", path.display()),
        ));
    }
    Ok(file)
}
