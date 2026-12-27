//! Reading and updating a capture operation row.

use super::*;

pub(super) struct OperationRow {
    pub(super) request_digest: String,
    pub(super) state: String,
    pub(super) lineage_record_id: Option<String>,
    pub(super) outcome_code: Option<String>,
    pub(super) outcome_detail: Option<String>,
}

pub(super) fn load_operation(
    connection: &rusqlite::Connection,
    operation_id: &OperationId,
) -> Result<Option<OperationRow>, CaptureError> {
    Ok(connection
        .query_row(
            "SELECT request_digest, state, lineage_record_id, outcome_code, outcome_detail
             FROM capture_operations WHERE operation_id = ?1",
            [operation_id.as_str()],
            |row| {
                Ok(OperationRow {
                    request_digest: row.get(0)?,
                    state: row.get(1)?,
                    lineage_record_id: row.get(2)?,
                    outcome_code: row.get(3)?,
                    outcome_detail: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Stored and reported failure details come from Git's stderr, which the
/// repository controls: keep at most this many bytes.
pub(super) const MAX_DETAIL_BYTES: usize = 4096;

pub(super) fn bounded(detail: &str) -> String {
    if detail.len() <= MAX_DETAIL_BYTES {
        return detail.to_string();
    }
    let mut end = MAX_DETAIL_BYTES;
    while !detail.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [truncated]", &detail[..end])
}

pub(super) fn set_state(
    store: &mut CollaborationStore,
    operation_id: &OperationId,
    state: &str,
    outcome: Option<(&str, &str)>,
) -> Result<(), CaptureError> {
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute(
        "UPDATE capture_operations
         SET state = ?2, outcome_code = ?3, outcome_detail = ?4, updated_ms = ?5
         WHERE operation_id = ?1",
        rusqlite::params![
            operation_id.as_str(),
            state,
            outcome.map(|(code, _)| code),
            outcome.map(|(_, detail)| bounded(detail)),
            now_ms()
        ],
    )?;
    // A terminal failure gives up the intent root and the reservation: an
    // operation that is not running protects nothing.
    if matches!(state, "incomplete" | "failed" | "refused" | "aborted") {
        transaction.execute(
            "UPDATE retention_roots SET released_ms = ?2
             WHERE operation_id = ?1 AND kind = 'capture_intent' AND released_ms IS NULL",
            rusqlite::params![operation_id.as_str(), now_ms()],
        )?;
    }
    transaction.commit()?;
    Ok(())
}
