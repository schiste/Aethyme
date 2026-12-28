//! Active leases, whether their holders live, and release requests.

use super::*;

pub(super) fn read_lease_liveness(
    broker: &Broker,
    now_ms: i64,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Result<
    (
        Vec<crate::Lease>,
        Vec<crate::lease_liveness::LeaseLivenessView>,
    ),
    BrokerOpError,
> {
    let liveness_started = std::time::Instant::now();
    let leases = broker.store.active_leases()?;
    let lease_liveness = crate::lease_liveness::assess(
        &broker.store,
        &leases,
        crate::session_holder::ProcessTable::snapshot().as_ref(),
        now_ms,
        crate::lease_liveness::LeaseLivenessPolicy::load(&broker.main_root),
    )?;
    phase_timings_ms.insert(
        "lease_liveness".into(),
        liveness_started.elapsed().as_millis() as u64,
    );
    Ok((leases, lease_liveness))
}

pub(super) fn read_release_requests(
    broker: &Broker,
    leases: &[crate::Lease],
    now_ms: i64,
    advice: &mut Vec<StatusAdvice>,
) -> Result<Vec<crate::lease_requests::LeaseReleaseRequest>, BrokerOpError> {
    let lease_release_requests: Vec<_> = {
        let _span = crate::phase_telemetry::span("status_lease_release_requests");
        broker.status_lease_release_requests(leases, now_ms)?
    };
    for request in lease_release_requests
        .iter()
        .filter(|request| request.state == crate::lease_requests::RequestState::Pending)
    {
        advice.push(StatusAdvice {
                id: "lease.release-requested",
                severity: StatusAdviceSeverity::Notice,
                reason: "another session asked this session to release a lease",
                summary: format!(
                    "session {} asked session {} to release {} (request {}); optional heads-up, no reply needed; the sender is not waiting and no lease blocks edits: {}",
                    request.requester_session_id,
                    request.holder_session_id,
                    request.path,
                    request.request_id,
                    request.reason
                ),
                session_id: Some(request.holder_session_id),
                queue_entry_id: None,
                evidence: vec![
                    format!("requester: session {}", request.requester_session_id),
                    format!("holder: session {}", request.holder_session_id),
                    format!("state: {}", request.state.as_str()),
                ],
                commands: crate::lease_requests::holder_commands(request),
            });
    }
    Ok(lease_release_requests)
}
