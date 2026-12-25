//! Assessment for the automatic abandonment path.

use super::*;

/// Only the automatic abandonment path may use exact dead shared-service
/// evidence. Ordinary claim/status consumers retain conservative semantics.
pub(crate) fn assess_for_abandonment(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    assess_for_cleanup(store, leases, table, now_ms, policy, true)
}

/// As for ordinary abandonment, but classify an exact still-running holder
/// as a typed task-lease expiry. The caller supplies only expiry evidence it
/// revalidated from the current holder event and session activity.
pub(crate) fn assess_for_abandonment_with_task_lease_expiry(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
    session_id: i64,
    expired_at: i64,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    assess_for_cleanup_with_task_lease_expiry(
        store,
        leases,
        table,
        now_ms,
        policy,
        true,
        Some((
            session_id,
            HolderObservation::TaskLeaseExpired { since: expired_at },
        )),
    )
}

/// As for ordinary abandonment, but classify an exact still-running holder
/// that moved on to another session at `moved_on_since` as a typed
/// `holder_moved_on`: its claims hold only until the stale grace has run from
/// that binding. The caller supplies only evidence it derived from the
/// current holder event and the session's activity; an unrecorded holder or an
/// unavailable process table is never converted.
pub(crate) fn assess_for_abandonment_moved_on(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
    session_id: i64,
    moved_on_since: i64,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    assess_for_cleanup_with_task_lease_expiry(
        store,
        leases,
        table,
        now_ms,
        policy,
        true,
        Some((
            session_id,
            HolderObservation::MovedOn {
                since: moved_on_since,
            },
        )),
    )
}
