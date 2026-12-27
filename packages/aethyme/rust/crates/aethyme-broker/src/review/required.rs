//! The lifecycle a command requires.

use super::*;

pub(super) fn required_lifecycle(
    broker: &mut Broker,
    session_id: i64,
) -> Result<ReviewLifecycle, BrokerOpError> {
    broker
        .store()
        .review_lifecycle_for_session(session_id)?
        .ok_or_else(|| BrokerOpError::ReviewLifecycle {
            reason: format!("session {session_id} has no review lifecycle"),
        })
}

pub(super) fn required_live_lifecycle(
    broker: &mut Broker,
    session_id: i64,
) -> Result<ReviewLifecycle, BrokerOpError> {
    let lifecycle = required_lifecycle(broker, session_id)?;
    let session = broker.store().session(session_id)?;
    if session.status.is_closed() {
        return review_error(&format!(
            "session {session_id} is closed; `review show` remains available for diagnostics, but review mutations require `aethyme broker advanced review reassign --session {session_id} --to-session <live-id> --reason <text>` or `aethyme broker advanced review abandon --session {session_id} --reason <text>`"
        ));
    }
    Ok(lifecycle)
}

pub(super) fn review_recovery_reason_digest(reason: &str) -> Result<String, BrokerOpError> {
    let trimmed = reason.trim();
    if trimmed.is_empty() || trimmed.len() > 500 {
        return review_error("review recovery --reason must contain 1 to 500 characters");
    }
    Ok(format!("{:x}", Sha256::digest(trimmed.as_bytes())))
}

pub(super) fn require_enabled(policy: &ReviewPolicy) -> Result<(), BrokerOpError> {
    if policy.enabled {
        Ok(())
    } else {
        review_error("review coordination is disabled; add an explicit [review] policy")
    }
}
