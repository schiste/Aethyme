//! Exclusive use and reading the response marker.

use super::*;

pub(crate) struct ResponseExclusive {
    pub(super) _file: File,
}

/// Try to take the purge barrier without waiting behind any reader.
pub(crate) fn try_response_exclusive(
    store: &CollaborationStore,
) -> Result<Option<ResponseExclusive>, SensitiveError> {
    let path = lock_path(store);
    if RESPONSE_READERS.with(|readers| readers.borrow().contains_key(&path)) {
        return Ok(None);
    }
    let file = open_response_lock(store)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(ResponseExclusive { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(error)) => Err(SensitiveError::Io(error)),
    }
}

pub(crate) fn tombstone_present_for_project_dir(
    project_dir: &Path,
) -> Result<bool, SensitiveError> {
    let project_key = project_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SensitiveError::Invalid("project key is missing".into()))?;
    crate::collaboration_state::ProjectKey::parse(project_key)
        .map_err(|error| SensitiveError::Invalid(error.to_string()))?;
    Ok(read_marker_at(project_dir, project_key)?.is_some())
}

pub(super) fn read_marker(store: &CollaborationStore) -> Result<Option<Marker>, SensitiveError> {
    read_marker_at(store.project_dir(), store.project().as_str())
}

pub(super) fn read_marker_at(
    project_dir: &Path,
    project_key: &str,
) -> Result<Option<Marker>, SensitiveError> {
    let path = marker_path_for_project_dir(project_dir)?;
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !metadata.file_type().is_file() || metadata.len() > MAX_MARKER_BYTES as u64 {
        return Err(SensitiveError::Invalid(
            "external tombstone file profile".into(),
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut bytes = Vec::new();
    options
        .open(path)?
        .take(MAX_MARKER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(SensitiveError::Invalid("external tombstone size".into()));
    }
    let marker: Marker = serde_json::from_slice(&bytes)?;
    if marker.version != 1
        || marker.scope_kind != SCOPE_KIND
        || marker.scope_id != project_key
        || marker.project_key != project_key
        || RecordId::parse(&marker.incident_id).is_err()
        || !marker.request_digest.starts_with("sha256:")
        || !marker.authority_epoch.starts_with("sha256:")
    {
        return Err(SensitiveError::Invalid("external tombstone fields".into()));
    }
    Ok(Some(marker))
}
