//! Coordinated operation projection.

use super::*;

pub(super) type RowResult<T> = Result<Result<T, BrokerError>, rusqlite::Error>;

pub(super) fn coordinated_operation_from_row(
    row: &rusqlite::Row<'_>,
) -> RowResult<CoordinatedOperation> {
    let provider: String = row.get(2)?;
    let effect: String = row.get(5)?;
    let status: String = row.get(6)?;
    let identity_provenance: String = row.get(16)?;
    let agent_provenance: Option<serde_json::Value> = row
        .get::<_, Option<String>>(17)?
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                17,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
    Ok((|| {
        Ok(CoordinatedOperation {
            id: row.get(0)?,
            session_id: row.get(1)?,
            provider: OperationProvider::parse(&provider)?,
            repository: row.get(3)?,
            scope: row.get(4)?,
            effect: OperationEffect::parse(&effect)?,
            status: OperationStatus::parse(&status)?,
            authorization_reason: row.get(7)?,
            command_json: row.get(8)?,
            pid: row.get(9)?,
            exit_code: row.get(10)?,
            details_json: row.get(11)?,
            created_at: row.get(12)?,
            updated_at: row.get(13)?,
            finished_at: row.get(14)?,
            host_operation_id: row.get(15)?,
            identity_provenance: OperationIdentityProvenance::parse(&identity_provenance)?,
            agent_provenance,
        })
    })())
}
