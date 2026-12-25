//! Liveness of a set of leases.

use super::*;

/// Liveness of every given lease, one holder lookup per session.
pub fn assess(
    store: &crate::BrokerStore,
    leases: &[crate::Lease],
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    policy: LeaseLivenessPolicy,
) -> Result<Vec<LeaseLivenessView>, crate::BrokerOpError> {
    assess_for_cleanup(store, leases, table, now_ms, policy, false)
}

/// Sessions whose holder is gone past the grace: their leases no longer
/// count as conflicts.
pub fn released_by_grace(views: &[LeaseLivenessView]) -> std::collections::HashSet<i64> {
    views
        .iter()
        .filter(|view| view.liveness == LeaseLiveness::Stale && !view.liveness_evidence.holds)
        .map(|view| view.session_id)
        .collect()
}
