//! Releasing a lease, asking a holder to, and answering.

use super::*;

pub(super) fn leases_release(
    parsed: &Parsed,
    broker: &mut crate::Broker,
) -> Result<(), UsageError> {
    let path = parsed
        .positional
        .get(1)
        .ok_or(UsageError::Message("release requires a path".into()))?;
    let session = parsed.session.ok_or(UsageError::Message(
        "release requires --session <id>".into(),
    ))?;
    broker.store().release_explicit_lease(session, path)?;
    if parsed.json {
        out!("{{\"released\":{}}}", serde_json::to_string(path)?);
    } else {
        out!("Session {session} released {path}.");
    }
    Ok(())
}

pub(super) fn leases_request_release(
    parsed: &Parsed,
    broker: &mut crate::Broker,
) -> Result<(), UsageError> {
    let path = parsed.positional.get(1).ok_or(UsageError::Message(
        "request-release requires a path".into(),
    ))?;
    let session = parsed.session.ok_or(UsageError::Message(
        "request-release requires --session <id>".into(),
    ))?;
    let reason = parsed.reason.as_deref().ok_or(UsageError::Message(
        "request-release requires --reason <why>".into(),
    ))?;
    let requests = broker.request_lease_release(session, path, reason)?;
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({ "requests": requests }))?
        );
    } else {
        for request in &requests {
            out!(
                "Request {}: session {} asked session {} to release {} [{}].",
                request.request_id,
                request.requester_session_id,
                request.holder_session_id,
                request.path,
                request.state.as_str()
            );
        }
        out!(
            "These requests are optional heads-ups: keep working in your own worktree and do not wait for a reply. The holder may ignore them, and a path lease never blocks your edits or submit. Coordinate with the holder only if you change the same lines."
        );
    }
    Ok(())
}

pub(super) fn leases_answer(
    parsed: &Parsed,
    broker: &mut crate::Broker,
    action: &str,
) -> Result<(), UsageError> {
    let request_id = parsed
        .positional
        .get(1)
        .and_then(|id| id.parse::<i64>().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| UsageError::Message(format!("{action} requires a positive request id")))?;
    let session = parsed
        .session
        .ok_or_else(|| UsageError::Message(format!("{action} requires --session <holder>")))?;
    let request = if action == "ack" {
        broker.ack_lease_release(session, request_id)?
    } else {
        let reason = parsed.reason.as_deref().ok_or(UsageError::Message(
            "decline requires --reason <why>".into(),
        ))?;
        broker.decline_lease_release(session, request_id, reason)?
    };
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&request)?);
    } else {
        out!(
            "Request {} is {}: {}.",
            request.request_id,
            request.state.as_str(),
            request.path
        );
    }
    Ok(())
}
