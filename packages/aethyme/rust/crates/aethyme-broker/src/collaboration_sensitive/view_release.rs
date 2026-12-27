//! Recording released view holds and unresolved work.

use super::*;

/// Record a hold file removed by the narrow post-tombstone metadata operation.
/// This is a no-op before an incident inventory exists. Once inventoried, a
/// missing file is accepted only after this durable state transition.
pub(crate) fn record_released_view_hold(
    store: &mut CollaborationStore,
    path: &Path,
) -> Result<(), SensitiveError> {
    let Some(marker) = read_marker(store)? else {
        return Ok(());
    };
    let relative = path
        .strip_prefix(store.project_dir())
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| {
            SensitiveError::Invalid("released view hold path is outside project".into())
        })?;
    let parts = relative.split('/').collect::<Vec<_>>();
    if parts.len() != 4 || parts[0] != "views" || parts[2] != "holds" || parts[3].is_empty() {
        return Err(SensitiveError::Invalid(
            "released view hold path is not a single inventoried hold entry".into(),
        ));
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => {
            return Err(SensitiveError::Invalid(
                "released view hold still exists after removal".into(),
            ));
        }
    }
    let state: Option<String> = store
        .read_connection()
        .query_row(
            "SELECT state FROM local_sensitive_items
             WHERE incident_id=?1 AND relative_path=?2",
            rusqlite::params![marker.incident_id, relative],
            |row| row.get(0),
        )
        .optional()?;
    match state.as_deref() {
        None | Some("deleted") => Ok(()),
        Some("pending") => {
            store.connection().execute(
                "UPDATE local_sensitive_items SET state='deleted'
                 WHERE incident_id=?1 AND relative_path=?2 AND state='pending'",
                rusqlite::params![marker.incident_id, relative],
            )?;
            Ok(())
        }
        Some("residual") | Some(_) => Err(SensitiveError::Mismatch),
    }
}

pub(super) fn unresolved_work(store: &CollaborationStore) -> Result<bool, SensitiveError> {
    let checks = [
        "SELECT EXISTS(SELECT 1 FROM local_native_gate_jobs WHERE state IN ('dispatching','unknown'))",
        "SELECT EXISTS(SELECT 1 FROM local_controller_runs WHERE state IN ('dispatching','unknown'))",
        "SELECT EXISTS(SELECT 1 FROM local_controller_services WHERE state='dispatching')",
        "SELECT EXISTS(SELECT 1 FROM local_agent_dispatches WHERE state IN ('intent','unknown'))",
        "SELECT EXISTS(SELECT 1 FROM local_budget_reservations WHERE phase IN ('completion_pending','consumption_unknown'))",
        "SELECT EXISTS(SELECT 1 FROM local_waves WHERE phase IN ('composing','verifying','outcome_unknown'))",
    ];
    for sql in checks {
        let exists: bool = store
            .read_connection()
            .query_row(sql, [], |row| row.get(0))?;
        if exists {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileItem {
    pub(super) relative_path: String,
    pub(super) sha256: String,
    pub(super) bytes: u64,
}

pub(super) fn hash_file(path: &Path) -> Result<(String, u64), SensitiveError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(SensitiveError::Invalid(format!(
            "managed path is not a regular file: {}",
            path.display()
        )));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() != metadata.len() {
        return Err(SensitiveError::Invalid(
            "managed file changed while opening".into(),
        ));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    let after = file.metadata()?;
    if after.len() != metadata.len() {
        return Err(SensitiveError::Invalid(
            "managed file changed while hashing".into(),
        ));
    }
    Ok((format!("sha256:{:x}", hash.finalize()), metadata.len()))
}
