//! Comparable attempts that are still unresolved.

use super::*;

/// Whether one stored managed-attempt row is the exact canonical decision
/// represented by this already validated request.
#[cfg(test)]
pub(super) fn managed_attempt_decision_matches(
    request: &ResolutionRequest,
    key: &str,
    kind: &str,
    members: &str,
    paths: &str,
) -> bool {
    request.decision.key() == key
        && request.decision.kind == kind
        && join_set(&request.decision.members) == members
        && join_set(&request.decision.paths) == paths
}

/// Whether an unresolved async managed attempt reserves a comparable
/// contribution/path decision. The durable key is rederived from its bounded,
/// canonical member/path sets before it can block admission.
pub(crate) fn has_unresolved_managed_comparable_in_transaction(
    connection: &rusqlite::Connection,
    request: &ResolutionRequest,
) -> Result<bool, ResolutionError> {
    let mut statement = connection.prepare(
        "SELECT decision_key,members,paths FROM resolution_attempts
         WHERE kind=?1 AND resolver='local-managed-resolution'
           AND session_label IS NULL AND outcome IS NULL
           AND async_state IN ('dispatching','outcome_unknown')
         ORDER BY attempt_id",
    )?;
    let rows = statement.query_map([request.decision.kind], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (key, raw_members, raw_paths) = row?;
        let members = decode_canonical_decision_set(&raw_members)?;
        let paths = decode_canonical_decision_set(&raw_paths)?;
        let stored = Decision {
            kind: request.decision.kind,
            members,
            paths,
        };
        if stored.key() != key {
            return Err(invalid(
                "unresolved managed attempt decision key does not match",
            ));
        }
        if request.decision.comparable(&stored.members, &stored.paths) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn attempts_used(
    store: &CollaborationStore,
    decision: &Decision,
) -> Result<u32, ResolutionError> {
    let connection = store.read_connection();
    let exists: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'resolution_attempts'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Ok(0);
    }
    comparable_attempts(connection, decision)
}

/// Insert the comparable-decision charge into an already-open transaction.
/// Callers supply the archived request, not a member/path summary, so the
/// decision key and allowance query always come from the validated record.
pub(super) fn charge_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    request: &ResolutionRequest,
    record: &RecordRef,
    resolver: &str,
) -> Result<Option<(u32, i64)>, ResolutionError> {
    charge_in_transaction_with_metadata(transaction, request, record, resolver, None)
}
