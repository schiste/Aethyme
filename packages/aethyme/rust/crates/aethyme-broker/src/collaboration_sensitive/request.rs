//! The request digest, operator and marker.

use super::*;

pub(super) fn request_digest(
    project: &str,
    incident_id: &str,
    issuer: &str,
    uid: u32,
    epoch: &str,
    reason: ReasonCode,
) -> String {
    let body = serde_json::to_vec(&(
        1u32,
        project,
        incident_id,
        issuer,
        uid,
        epoch,
        SCOPE_KIND,
        project,
        reason.as_str(),
    ))
    .expect("fixed primitive incident fields serialize");
    format!("sha256:{:x}", Sha256::digest(body))
}

pub(super) fn operator_uid() -> Result<u32, SensitiveError> {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` has no preconditions and only reads the effective UID.
        Ok(unsafe { libc::geteuid() })
    }
    #[cfg(not(unix))]
    {
        Err(SensitiveError::Invalid(
            "trusted local operator identity is unavailable on this platform".into(),
        ))
    }
}

pub(super) fn create_marker(
    store: &CollaborationStore,
    marker: &Marker,
) -> Result<(), SensitiveError> {
    let path = marker_path(store)?;
    let parent = path
        .parent()
        .ok_or_else(|| SensitiveError::Invalid("tombstone directory".into()))?;
    fs::create_dir_all(parent)?;
    crate::host_state::protect_host_state_path(parent, true)?;
    let bytes = serde_json::to_vec(marker)?;
    if bytes.len() > MAX_MARKER_BYTES {
        return Err(SensitiveError::Invalid("external tombstone size".into()));
    }
    let mut temporary = tempfile::Builder::new()
        .prefix(".sensitive-response-")
        .tempfile_in(parent)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(&path) {
        Ok(_) => sync_directory(parent)?,
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = read_marker(store)?.ok_or_else(|| {
                SensitiveError::Invalid("tombstone vanished during creation".into())
            })?;
            if existing != *marker {
                return Err(SensitiveError::Mismatch);
            }
        }
        Err(error) => return Err(error.error.into()),
    }
    Ok(())
}
