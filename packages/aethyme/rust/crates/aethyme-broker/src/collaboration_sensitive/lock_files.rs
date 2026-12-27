//! Opening the response lock.

use super::*;

pub(super) fn marker_path(store: &CollaborationStore) -> Result<PathBuf, SensitiveError> {
    marker_path_for_project_dir(store.project_dir())
}

pub(super) fn open_response_lock_at(project_dir: &Path) -> Result<File, SensitiveError> {
    let path = lock_path_for_project_dir(project_dir);
    let parent = path
        .parent()
        .ok_or_else(|| SensitiveError::Invalid("response lock directory".into()))?;
    fs::create_dir_all(parent)?;
    crate::host_state::protect_host_state_path(parent, true)?;
    Ok(open_lock_file(&path)?)
}

pub(super) fn open_response_lock(store: &CollaborationStore) -> Result<File, SensitiveError> {
    open_response_lock_at(store.project_dir())
}

pub(super) fn open_existing_response_lock_read_only(
    store: &CollaborationStore,
) -> Result<File, SensitiveError> {
    let path = lock_path(store);
    let parent = path
        .parent()
        .ok_or_else(|| SensitiveError::Invalid("response lock directory".into()))?;
    for directory in [
        parent,
        parent
            .parent()
            .ok_or_else(|| SensitiveError::Invalid("response lock authority directory".into()))?,
    ] {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(SensitiveError::Invalid(format!(
                "response lock directory {} is not a real directory",
                directory.display()
            )));
        }
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(&path)?;
    if !file.metadata()?.is_file() {
        return Err(SensitiveError::Invalid(format!(
            "response lock {} is not a regular file",
            path.display()
        )));
    }
    Ok(file)
}
