//! Recording dispatch and uncertainty.

use super::*;

/// Record operator dispatch intent before the caller hands the exported
/// request to an external agent. This does not dispatch, prove appointment, or
/// authenticate `session_label`. A repeated call or process restart never
/// returns the payload again.
pub fn mark_attempt_dispatching(
    store: &mut CollaborationStore,
    token: &str,
    session_label: &str,
) -> Result<ResolutionAttemptStatus, ResolutionError> {
    validate_attempt_binding(token, "attempt token")?;
    validate_attempt_binding(session_label, "session label")?;
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = attempt_status_conn(&transaction, token, session_label)?;
    if current.state != ResolutionAttemptState::Exported {
        return Err(invalid("attempt is not in the exported state"));
    }
    transaction.execute(
        "UPDATE resolution_attempts SET async_state='dispatching'
         WHERE async_token=?1 AND session_label=?2 AND async_state='exported'",
        rusqlite::params![token, session_label],
    )?;
    let status = attempt_status_conn(&transaction, token, session_label)?;
    transaction.commit()?;
    Ok(status)
}

/// Mark delivery/completion as uncertain without clearing the charge or
/// permitting another dispatch. Importing a late response remains possible.
pub fn mark_attempt_unknown(
    store: &mut CollaborationStore,
    token: &str,
    session_label: &str,
    detail: &str,
) -> Result<ResolutionAttemptStatus, ResolutionError> {
    validate_attempt_binding(token, "attempt token")?;
    validate_attempt_binding(session_label, "session label")?;
    if detail.trim().is_empty() || detail.len() > 4096 {
        return Err(invalid("unknown-attempt detail"));
    }
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = attempt_status_conn(&transaction, token, session_label)?;
    match current.state {
        ResolutionAttemptState::Exported | ResolutionAttemptState::Dispatching => {
            transaction.execute(
                "UPDATE resolution_attempts SET async_state='outcome_unknown', detail=?2
                 WHERE async_token=?1 AND session_label=?3
                   AND async_state IN ('exported','dispatching')",
                rusqlite::params![token, detail, session_label],
            )?;
        }
        ResolutionAttemptState::OutcomeUnknown if current.detail.as_deref() == Some(detail) => {}
        _ => return Err(invalid("attempt is no longer exportable or dispatching")),
    }
    let status = attempt_status_conn(&transaction, token, session_label)?;
    transaction.commit()?;
    Ok(status)
}

pub(super) fn validate_attempt_binding(value: &str, label: &str) -> Result<(), ResolutionError> {
    if OperationId::parse(value).is_err() {
        return Err(invalid(label));
    }
    Ok(())
}
