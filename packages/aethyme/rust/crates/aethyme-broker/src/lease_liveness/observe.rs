//! Observing a lease holder.

use super::*;

/// What the broker can see of a session's holder right now, without writing.
/// A holder seen gone for the first time reads as gone since `now_ms`; the
/// grace clock only advances once [`record_gone_holders`] has persisted it.
pub fn observe_holder(
    store: &crate::BrokerStore,
    session_id: i64,
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
) -> Result<(HolderObservation, Option<i64>), crate::BrokerOpError> {
    observe_holder_for_cleanup(store, session_id, table, now_ms, false)
}

pub(super) fn observe_holder_for_cleanup(
    store: &crate::BrokerStore,
    session_id: i64,
    table: Option<&crate::session_holder::ProcessTable>,
    now_ms: i64,
    abandoned_session: bool,
) -> Result<(HolderObservation, Option<i64>), crate::BrokerOpError> {
    let Some(holder) = crate::session_holder::recorded_holder(store, session_id)? else {
        return Ok((HolderObservation::NoRecordedHolder, None));
    };
    if crate::session_holder::is_shared_agent_service(&holder.command) {
        // A legacy shared-service binding remains an ownership record, but
        // service uptime proves neither this task's activity nor its death.
        if !abandoned_session {
            return Ok((HolderObservation::NoRecordedHolder, Some(holder.pid)));
        }
        let Some(table) = table else {
            return Ok((HolderObservation::ProcessTableUnavailable, Some(holder.pid)));
        };
        // An absent daemon alone is not evidence that this task is abandoned.
        // Require a persisted gone event for this exact binding, then apply
        // the ordinary lease grace below through `classify`.
        if table.is_alive(&holder) {
            return Ok((HolderObservation::NoRecordedHolder, Some(holder.pid)));
        }
        return Ok((
            match recorded_gone_since(store, session_id, &holder)? {
                Some(since) => HolderObservation::Gone { since },
                None => HolderObservation::NoRecordedHolder,
            },
            Some(holder.pid),
        ));
    }
    let Some(table) = table else {
        return Ok((HolderObservation::ProcessTableUnavailable, Some(holder.pid)));
    };
    if table.is_alive(&holder) {
        return Ok((HolderObservation::Running, Some(holder.pid)));
    }
    let since = recorded_gone_since(store, session_id, &holder)?.unwrap_or(now_ms);
    let since = gone_since_anchored_to_boot(&holder, since, crate::host_boot::boot_time_ms());
    Ok((HolderObservation::Gone { since }, Some(holder.pid)))
}
