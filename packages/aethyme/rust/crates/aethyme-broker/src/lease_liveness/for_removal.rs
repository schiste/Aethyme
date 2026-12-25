//! Assessment before a checkout is removed.

use super::*;

pub(super) fn assess_for_cleanup(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
    abandoned_session: bool,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    assess_for_cleanup_with_task_lease_expiry(
        store,
        leases,
        table,
        now_ms,
        policy,
        abandoned_session,
        None,
    )
}

pub(super) fn assess_for_cleanup_with_task_lease_expiry(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
    abandoned_session: bool,
    running_as: Option<(i64, HolderObservation)>,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    let mut holders = std::collections::HashMap::new();
    let mut views = Vec::with_capacity(leases.len());
    for lease in leases {
        let ((observation, pid), activity) = match holders.entry(lease.session_id) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let (mut observation, pid) = observe_holder_for_cleanup(
                    store,
                    lease.session_id,
                    table,
                    now_ms,
                    abandoned_session,
                )?;
                // The caller's typed evidence (a task lease expiry, a holder
                // that moved on) replaces only an exact running holder: an
                // unrecorded holder or an unreadable table is never converted.
                if matches!(observation, HolderObservation::Running)
                    && let Some((typed_session_id, typed)) = &running_as
                    && *typed_session_id == lease.session_id
                {
                    observation = typed.clone();
                }
                entry.insert((
                    (observation, pid),
                    store.session(lease.session_id)?.last_activity_at,
                ))
            }
        };
        let (liveness, liveness_evidence) = classify(
            lease.released_at.is_some(),
            observation,
            *pid,
            *activity,
            now_ms,
            policy,
        );
        if liveness_evidence.basis == "holder_moved_on" && !liveness_evidence.holds {
            crate::phase_telemetry::add(
                "lease_claim_ignored_holder_moved_on",
                std::time::Duration::ZERO,
            );
        }
        views.push(LeaseLivenessView {
            lease_id: lease.id,
            session_id: lease.session_id,
            path: lease.path.clone(),
            kind: lease.kind,
            liveness,
            liveness_evidence,
        });
    }
    Ok(views)
}
