//! Where the witness file lives and how it is read.

use super::*;

pub(super) fn directory(store: &CollaborationStore) -> Result<PathBuf, AuthorityError> {
    directory_for(store.project_dir())
}

pub(super) fn directory_for(project: &Path) -> Result<PathBuf, AuthorityError> {
    let parent = project
        .parent()
        .ok_or_else(|| AuthorityError::Invalid("project directory".into()))?;
    let key = project
        .file_name()
        .ok_or_else(|| AuthorityError::Invalid("project key".into()))?;
    Ok(parent.join(".local-authority").join(key))
}

pub(super) fn prepare(path: &Path) -> Result<(), AuthorityError> {
    let parent = path
        .parent()
        .ok_or_else(|| AuthorityError::Invalid("witness directory".into()))?;
    std::fs::create_dir_all(parent)?;
    crate::host_state::protect_host_state_path(parent, true)?;
    std::fs::create_dir_all(path)?;
    crate::host_state::protect_host_state_path(path, true)?;
    sync_directory(parent)?;
    Ok(())
}

pub(super) fn read(path: &Path) -> Result<Witness, AuthorityError> {
    let witness = path.join("witness.json");
    if !std::fs::symlink_metadata(&witness)?.file_type().is_file() {
        return Err(AuthorityError::Invalid(
            "witness must be a regular file".into(),
        ));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&witness)?;
    if !file.metadata()?.is_file() {
        return Err(AuthorityError::Invalid(
            "witness must be a regular file".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(AuthorityError::Invalid("witness size".into()));
    }
    let w: Witness = serde_json::from_slice(&bytes)?;
    if !matches!((w.version, w.origin), (1, None) | (2, Some(_)))
        || RecordId::parse(w.epoch.as_str()).is_err()
        || w.checkpoint
            .as_ref()
            .is_some_and(|v| RecordId::parse(v).is_err())
        || (w.status == Status::Active && w.checkpoint.is_some())
    {
        return Err(AuthorityError::Invalid("witness fields".into()));
    }
    Ok(w)
}
