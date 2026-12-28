//! Claiming one path, or several independently.

use super::*;

pub(super) fn leases_claim(parsed: &Parsed, broker: &mut crate::Broker) -> Result<(), UsageError> {
    let path = parsed
        .positional
        .get(1)
        .ok_or(UsageError::Message("claim requires a path".into()))?;
    let session = parsed
        .session
        .ok_or(UsageError::Message("claim requires --session <id>".into()))?;
    let session_info = broker.store().session(session)?;
    let paths = &parsed.positional[1..];
    if paths.len() > 1 {
        return claim_many(parsed, broker, session, &session_info, paths);
    }
    claim_one(parsed, broker, session, &session_info, path)
}
