//! Persisting that a holder is gone.

use super::*;

/// Persist the first sighting of each live session's holder being gone, so
/// the stale grace runs from that moment rather than restarting on every
/// read. Returns the sessions recorded now.
pub fn record_gone_holders(
    store: &mut crate::BrokerStore,
    session_ids: &[i64],
    table: &crate::session_holder::ProcessTable,
) -> Result<Vec<i64>, crate::BrokerOpError> {
    let mut recorded = Vec::new();
    for &session_id in session_ids {
        let Some(holder) = crate::session_holder::recorded_holder(store, session_id)? else {
            continue;
        };
        if table.is_alive(&holder) || recorded_gone_since(store, session_id, &holder)?.is_some() {
            continue;
        }
        store.append_event(
            crate::events::SESSION_HOLDER_GONE,
            Some(session_id),
            Some(&crate::events::session_holder_gone_payload(&holder)),
        )?;
        recorded.push(session_id);
    }
    Ok(recorded)
}

/// Persist exact absence observed by the final lease check. The caller
/// supplies the process table captured for this binding.
pub(crate) fn record_gone_holder_for_abandoned_session(
    store: &mut crate::BrokerStore,
    session_id: i64,
    binding_event_id: i64,
    holder: &crate::session_holder::AgentProcess,
    table: Option<&crate::session_holder::ProcessTable>,
    deadline: Option<std::time::Instant>,
) -> Result<GoneHolderWrite, crate::BrokerOpError> {
    let Some(table) = table else {
        return Ok(GoneHolderWrite::Skipped);
    };
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
        || table.is_alive(holder)
    {
        return Ok(GoneHolderWrite::Skipped);
    }
    match store.record_session_holder_gone_for_binding(session_id, binding_event_id, holder) {
        Ok(true) => Ok(GoneHolderWrite::Recorded),
        Ok(false) => Ok(GoneHolderWrite::Skipped),
        Err(crate::BrokerError::SessionRetirementDatabaseBusy) => Ok(GoneHolderWrite::DatabaseBusy),
        Err(error) => Err(error.into()),
    }
}
