//! Reporting the status of an incident.

use super::*;

pub fn status(
    store: &CollaborationStore,
    incident_id: &str,
) -> Result<IncidentStatus, SensitiveError> {
    let marker = read_marker(store)?.ok_or(SensitiveError::Mismatch)?;
    if marker.incident_id != incident_id {
        return Err(SensitiveError::Mismatch);
    }
    let (state, digest, inventory, database_cleanup_completed_ms): (
        String,
        String,
        Option<String>,
        Option<i64>,
    ) = store
        .read_connection()
        .query_row(
            "SELECT state,request_digest,inventory_digest,database_cleanup_completed_ms
             FROM local_sensitive_incidents WHERE id=?1",
            [incident_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or(SensitiveError::Quarantined)?;
    if digest != marker.request_digest {
        return Err(SensitiveError::Mismatch);
    }
    let mut items = Vec::new();
    let mut statement = store.read_connection().prepare(
        "SELECT relative_path,sha256,bytes,state FROM local_sensitive_items
         WHERE incident_id=?1 ORDER BY relative_path",
    )?;
    let rows = statement.query_map([incident_id], |row| {
        let bytes = row.get::<_, i64>(2)?;
        let bytes = u64::try_from(bytes).map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Integer,
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "negative sensitive inventory byte count",
                )),
            )
        })?;
        let path: String = row.get(0)?;
        Ok(ItemStatus {
            kind: if is_directory_item(&path) {
                "directory"
            } else {
                "file"
            }
            .into(),
            path,
            sha256: row.get(1)?,
            bytes,
            state: row.get(3)?,
        })
    })?;
    items.extend(rows.collect::<Result<Vec<_>, _>>()?);
    let mut database_tables = Vec::new();
    let mut statement = store.read_connection().prepare(
        "SELECT table_name,row_count,bytes,sha256,state
         FROM local_sensitive_table_inventory
         WHERE incident_id=?1 ORDER BY table_name",
    )?;
    let rows = statement.query_map([incident_id], |row| {
        let row_count = nonnegative_u64(row, 1, "negative sensitive table row count")?;
        let bytes = nonnegative_u64(row, 2, "negative sensitive table byte count")?;
        Ok(TableStatus {
            table: row.get(0)?,
            row_count,
            bytes,
            sha256: row.get(3)?,
            state: row.get(4)?,
        })
    })?;
    database_tables.extend(rows.collect::<Result<Vec<_>, _>>()?);
    let mut external_exports = Vec::new();
    let mut statement = store.read_connection().prepare(
        "SELECT path,kind,sha256,bytes,state FROM local_sensitive_exports ORDER BY path",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(ExportStatus {
            path: row.get(0)?,
            kind: row.get(1)?,
            sha256: row.get(2)?,
            bytes: nonnegative_u64(row, 3, "negative export byte count")?,
            state: row.get(4)?,
        })
    })?;
    external_exports.extend(rows.collect::<Result<Vec<_>, _>>()?);
    let mut residuals = Vec::new();
    let mut statement = store.read_connection().prepare(
        "SELECT code,relative_path,permanence,resolved_ms FROM local_sensitive_residuals
         WHERE incident_id=?1 ORDER BY code,relative_path",
    )?;
    let rows = statement.query_map([incident_id], |row| {
        Ok(ResidualStatus {
            code: row.get(0)?,
            path: row.get(1)?,
            permanence: row.get(2)?,
            resolved_ms: row.get(3)?,
        })
    })?;
    residuals.extend(rows.collect::<Result<Vec<_>, _>>()?);
    let managed_cleanup_complete = inventory.is_some()
        && database_cleanup_completed_ms.is_some()
        && database_tables.iter().all(|table| table.state == "cleared")
        && items.iter().all(|item| item.state == "deleted")
        && !residuals
            .iter()
            .any(|item| item.permanence == "unclassified");
    Ok(IncidentStatus {
        incident_id: incident_id.to_string(),
        scope: "entire project collaboration store".into(),
        state,
        request_digest: digest,
        managed_inventory_digest: inventory,
        database_cleanup_completed_ms,
        managed_cleanup_complete,
        items,
        database_tables,
        external_exports,
        residuals,
        limitations: vec![
            "external exports, Git worktrees/remotes, backups, process memory, and filesystem snapshots are unmanaged residuals",
            "older binaries and readers that already opened the store cannot be proven quiescent; state remains quarantined after managed deletion",
            "same-OS-user direct filesystem access is outside the cooperative boundary",
            "validated capture-operation lock files and authority lock roots remain unmanaged control-state residuals",
            "a database replacement from an older schema is unsupported and must remain frozen",
            "physical storage remapping and SSD wear-leveling are not verified erasure",
        ],
    })
}

pub(super) fn marker_for_incident(
    store: &CollaborationStore,
    incident_id: &str,
    confirmation: &str,
) -> Result<Marker, SensitiveError> {
    let marker = read_marker(store)?.ok_or(SensitiveError::Mismatch)?;
    if marker.incident_id != incident_id || marker.request_digest != confirmation {
        return Err(SensitiveError::Mismatch);
    }
    if operator_uid()? != marker.operator_uid {
        return Err(SensitiveError::Mismatch);
    }
    let witness = crate::local_authority::status(store)?;
    if witness.status != crate::local_authority::Status::Frozen
        || witness.epoch.as_str() != marker.authority_epoch
    {
        return Err(SensitiveError::NotFrozen);
    }
    Ok(marker)
}

pub(super) fn add_residual(
    store: &mut CollaborationStore,
    incident_id: &str,
    code: &str,
    path: &str,
    permanence: &str,
) -> Result<(), SensitiveError> {
    store.connection().execute(
        "INSERT OR IGNORE INTO local_sensitive_residuals
         (incident_id,code,relative_path,permanence) VALUES (?1,?2,?3,?4)
         ON CONFLICT(incident_id,code,relative_path) DO UPDATE SET resolved_ms=NULL",
        rusqlite::params![incident_id, code, path, permanence],
    )?;
    Ok(())
}
