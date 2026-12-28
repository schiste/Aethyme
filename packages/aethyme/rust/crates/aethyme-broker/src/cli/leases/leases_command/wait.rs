//! Waiting for other holders to let a path go.

use super::*;

pub(super) fn leases_wait(parsed: &Parsed, broker: &mut crate::Broker) -> Result<(), UsageError> {
    let path = parsed
        .positional
        .get(1)
        .ok_or(UsageError::Message("wait requires a path".into()))?;
    let session = parsed
        .session
        .ok_or(UsageError::Message("wait requires --session <id>".into()))?;
    let timeout = std::time::Duration::from_secs(parsed.timeout_seconds.unwrap_or(300));
    let path = crate::broker::normalize_lease_path(path)
        .map_err(|error| UsageError::Message(error.to_string()))?;
    let (outcome, code, requests) = wait_for_release(broker, session, &path, timeout)?;
    if parsed.json {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path,
                "outcome": outcome,
                "requests": requests,
            }))?
        );
    } else {
        out!("{path}: {outcome}");
    }
    if code != crate::exit_status::SUCCESS {
        return Err(UsageError::SilentExit(code));
    }
    Ok(())
}
