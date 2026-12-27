//! Decode job rows.

use super::*;

pub(super) fn valid_message(text: &str) -> Result<(), JobError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(JobError::Invalid("message exceeds 4096 bytes".into()));
    }
    Ok(())
}

pub(super) fn read_job(conn: &Connection, id: i64) -> Result<JobRecord, JobError> {
    conn.query_row(
        "SELECT id,repository,operation_json,deadline_ms,state,created_at_ms,updated_at_ms,
                cancellation_requested,progress_json,completion_json FROM service_jobs WHERE id=?1",
        [id],
        |r| {
            let operation = decode::<JobOperation>(r.get(2)?, 2)?;
            let state: String = r.get(4)?;
            let state = decode::<JobState>(
                serde_json::to_string(&state).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?,
                4,
            )?;
            let progress: Option<String> = r.get(8)?;
            let completion: Option<String> = r.get(9)?;
            Ok(JobRecord {
                id: r.get(0)?,
                repository: r.get(1)?,
                operation,
                deadline_ms: r.get(3)?,
                state,
                created_at_ms: r.get(5)?,
                updated_at_ms: r.get(6)?,
                cancellation_requested: r.get(7)?,
                progress: progress.map(|s| decode(s, 8)).transpose()?,
                completion: completion.map(|s| decode(s, 9)).transpose()?,
            })
        },
    )
    .optional()?
    .ok_or(JobError::NotFound(id))
}

fn decode<T: serde::de::DeserializeOwned>(encoded: String, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(&encoded).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}
