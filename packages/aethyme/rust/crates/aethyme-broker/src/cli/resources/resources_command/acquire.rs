//! Acquiring a request, and printing what was granted or refused.

use super::*;

pub(super) fn acquire_request(
    parsed: &Parsed,
    request: &crate::HostResourceRequest,
) -> Result<(), UsageError> {
    let mut coordinator = crate::HostResourceCoordinator::open_default()?;
    let wait = parsed
        .wait
        .as_deref()
        .map(parse_resource_duration)
        .transpose()?
        .unwrap_or_default();
    let started = std::time::Instant::now();
    // A zero wait makes one non-waiting attempt, which is queued
    // behind every live waiter like any other non-waiting request.
    let acquired = coordinator.acquire_with_wait(request, wait, |_| {});
    let wait_stats = coordinator.last_wait_stats();
    record_resource_wait_metric(wait_stats, None);
    let grant = match acquired {
        Ok(grant) => grant,
        Err(crate::HostResourceError::Conflict {
            code, conflicts, ..
        }) if parsed.json => {
            emit_contention_advice(&code);
            out!(
                "{}",
                serde_json::to_string_pretty(&ResourceAcquireFailure {
                    retryable: code == "resource_contention",
                    code: &code,
                    request_id: &request.request_id,
                    waited_ms: started.elapsed().as_millis(),
                    conflicts: &conflicts,
                    queue: wait_stats.and_then(|stats| stats.final_queue.as_ref()),
                })?
            );
            return Err(UsageError::SilentExit(75));
        }
        Err(error) => {
            if let crate::HostResourceError::Conflict { code, .. } = &error {
                emit_contention_advice(code);
            }
            return Err(error.into());
        }
    };
    if let Some(path) = parsed.grant_out.as_deref() {
        write_private_grant(path, &grant)?;
    }
    print_grant(parsed, &grant)?;
    Ok(())
}

fn print_grant(parsed: &Parsed, grant: &crate::HostResourceGrant) -> Result<(), UsageError> {
    if parsed.json && parsed.grant_out.is_some() {
        out!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "lease": grant.lease,
                "grant_path": parsed.grant_out,
            }))?
        );
    } else if parsed.json {
        out!("{}", serde_json::to_string_pretty(grant)?);
    } else {
        render_host_lease(&grant.lease);
        if let Some(path) = parsed.grant_out.as_deref() {
            out!("Private grant: {}", path.display());
        } else {
            out!("Ownership token: {}", grant.ownership_token);
            out!("Store the complete JSON grant privately for renew/release.");
        }
    }
    Ok(())
}
