//! Clearing managed tables and syncing the database.

use super::*;

pub(super) fn clear_managed_database(
    store: &mut CollaborationStore,
    incident_id: &str,
) -> Result<(), SensitiveError> {
    let project_dir = store.project_dir().to_path_buf();
    let database = project_dir.join("state.db");
    let connection = store.connection();
    connection.pragma_update(None, "secure_delete", "ON")?;
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    let result = (|| {
        let tables = {
            let mut statement = connection.prepare(
                "SELECT name FROM sqlite_master
                 WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name DESC",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for table in tables {
            if matches!(
                table.as_str(),
                "meta"
                    | "local_authority_state"
                    | "local_sensitive_incidents"
                    | "local_sensitive_items"
                    | "local_sensitive_residuals"
                    | "local_sensitive_exports"
                    | "local_sensitive_table_inventory"
            ) {
                continue;
            }
            let quoted = quote_identifier(&table);
            transaction.execute(&format!("DELETE FROM {quoted}"), [])?;
        }
        transaction.commit()?;

        // Exercise the crash boundary after managed table rows are deleted
        // but before the durable cleanup receipt can be published.
        #[cfg(test)]
        if INTERRUPT_AFTER_MANAGED_TABLE_DELETE.with(|interrupt| interrupt.replace(false)) {
            return Err(SensitiveError::Invalid(
                "injected interruption after managed table deletion".into(),
            ));
        }

        checkpoint_truncated(connection)?;
        connection.execute_batch("VACUUM")?;
        // In WAL mode VACUUM may commit pages to the WAL. The post-VACUUM
        // truncate checkpoint is part of the deletion proof, not optional
        // cleanup; inspect the frame counts as well as SQLite's busy flag.
        checkpoint_truncated(connection)?;
        sync_file_if_present(&database)?;
        sync_file_if_present(&project_dir.join("state.db-wal"))?;
        sync_directory(&project_dir)?;

        // Receipt and cleared-state rows are committed only after content
        // deletion, checkpoint, VACUUM, and file/directory sync succeeded.
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE local_sensitive_table_inventory SET state='cleared'
             WHERE incident_id=?1 AND state='pending'",
            [incident_id],
        )?;
        tx.execute(
            "UPDATE local_sensitive_incidents
             SET database_cleanup_completed_ms=?2,updated_ms=?2
             WHERE id=?1 AND database_cleanup_completed_ms IS NULL",
            rusqlite::params![incident_id, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    })();
    let foreign_keys = connection.pragma_update(None, "foreign_keys", "ON");
    match (result, foreign_keys) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(SensitiveError::Sqlite(error)),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn checkpoint_truncated(connection: &rusqlite::Connection) -> Result<(), SensitiveError> {
    let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
        connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 || (log_frames >= 0 && checkpointed_frames < log_frames) {
        return Err(SensitiveError::Busy);
    }
    Ok(())
}

fn sync_file_if_present(path: &Path) -> Result<(), SensitiveError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !metadata.file_type().is_file() {
        return Err(SensitiveError::Invalid(format!(
            "database durability path is not a regular file: {}",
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
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(SensitiveError::Invalid(
            "database durability path changed while opening".into(),
        ));
    }
    file.sync_all()?;
    Ok(())
}
