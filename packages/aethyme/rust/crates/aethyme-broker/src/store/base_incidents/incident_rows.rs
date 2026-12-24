//! Read base incident rows.

use super::*;

pub(super) const COLUMNS: &str =
    "id, base_commit, tree_hash, gate_name, definition_hash, execution_profile_hash,
    owner_session_id, repair_pr, test_ids_json, confirmed_run_id, confirmed_at,
    resolved_run_id, resolved_base_commit, resolved_at, confirmed_run_created_at";

pub(super) fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BaseFailureIncident> {
    let text: String = row.get(8)?;
    let test_ids = serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(BaseFailureIncident {
        id: row.get(0)?,
        base_commit: row.get(1)?,
        tree_hash: row.get(2)?,
        gate_name: row.get(3)?,
        definition_hash: row.get(4)?,
        execution_profile_hash: row.get(5)?,
        owner_session_id: row.get(6)?,
        repair_pr: row.get(7)?,
        test_ids,
        confirmed_run_id: row.get(9)?,
        confirmed_run_created_at: row.get(14)?,
        confirmed_at: row.get(10)?,
        resolved_run_id: row.get(11)?,
        resolved_base_commit: row.get(12)?,
        resolved_at: row.get(13)?,
    })
}

pub(super) fn get(
    conn: &rusqlite::Connection,
    id: i64,
) -> Result<BaseFailureIncident, BrokerError> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM base_failure_incidents WHERE id = ?1"),
        [id],
        from_row,
    )
    .optional()?
    .ok_or_else(|| invalid("incident not found"))
}

pub(super) fn check_oid(value: &str) -> Result<(), BrokerError> {
    if matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(invalid(
            "base commit and tree must be full object identifiers",
        ))
    }
}
