//! Deleting view files and directories.

use super::*;

pub(super) fn set_inventory_item_deleted(
    store: &mut CollaborationStore,
    incident_id: &str,
    item: &FileItem,
) -> Result<(), SensitiveError> {
    let changed = store.connection().execute(
        "UPDATE local_sensitive_items SET state='deleted'
         WHERE incident_id=?1 AND relative_path=?2 AND state='pending'",
        rusqlite::params![incident_id, item.relative_path],
    )?;
    if changed == 0 {
        let state: Option<String> = store
            .read_connection()
            .query_row(
                "SELECT state FROM local_sensitive_items
                 WHERE incident_id=?1 AND relative_path=?2",
                rusqlite::params![incident_id, item.relative_path],
                |row| row.get(0),
            )
            .optional()?;
        if state.as_deref() != Some("deleted") {
            return Err(SensitiveError::Invalid(
                "managed item state could not be durably advanced".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn delete_view_file(
    store: &mut CollaborationStore,
    incident_id: &str,
    item: &FileItem,
) -> Result<(), SensitiveError> {
    let path = safe_managed_path(store.project_dir(), &item.relative_path)?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let state: Option<String> = store
                .read_connection()
                .query_row(
                    "SELECT state FROM local_sensitive_items
                     WHERE incident_id=?1 AND relative_path=?2",
                    rusqlite::params![incident_id, item.relative_path],
                    |row| row.get(0),
                )
                .optional()?;
            if state.as_deref() != Some("deleted") {
                return Err(SensitiveError::Invalid(
                    "pending view file disappeared before durable state".into(),
                ));
            }
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => {
            if !metadata.file_type().is_file() {
                return Err(SensitiveError::Invalid(
                    "view file changed type after preflight".into(),
                ));
            }
            let (digest, bytes) = hash_file(&path)?;
            if digest != item.sha256 || bytes != item.bytes {
                return Err(SensitiveError::Invalid(
                    "view file changed after preflight".into(),
                ));
            }
            fs::remove_file(&path)?;
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
            set_inventory_item_deleted(store, incident_id, item)?;
        }
    }
    Ok(())
}

pub(super) fn delete_view_directory(
    store: &mut CollaborationStore,
    incident_id: &str,
    item: &FileItem,
) -> Result<(), SensitiveError> {
    let path = safe_managed_path(store.project_dir(), &item.relative_path)?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let state: Option<String> = store
                .read_connection()
                .query_row(
                    "SELECT state FROM local_sensitive_items
                     WHERE incident_id=?1 AND relative_path=?2",
                    rusqlite::params![incident_id, item.relative_path],
                    |row| row.get(0),
                )
                .optional()?;
            if state.as_deref() != Some("deleted") {
                return Err(SensitiveError::Invalid(
                    "pending view directory disappeared before durable state".into(),
                ));
            }
        }
        Err(error) => return Err(error.into()),
        Ok(metadata) => {
            if !metadata.file_type().is_dir() {
                return Err(SensitiveError::Invalid(
                    "view directory changed type after preflight".into(),
                ));
            }
            if fs::read_dir(&path)?.next().transpose()?.is_some() {
                return Err(SensitiveError::Invalid(
                    "view directory is not empty after child deletion".into(),
                ));
            }
            fs::remove_dir(&path)?;
            if let Some(parent) = path.parent() {
                sync_directory(parent)?;
            }
            set_inventory_item_deleted(store, incident_id, item)?;
        }
    }
    Ok(())
}
