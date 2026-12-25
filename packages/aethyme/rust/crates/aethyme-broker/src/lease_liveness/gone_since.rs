//! Since when a holder has been gone.

use super::*;

/// When a gone holder can be said gone since. A holder whose recorded start
/// provably predates the host boot died with the previous boot, however late
/// the broker first noticed: its stale grace runs from the boot instead of
/// restarting from the first command after a restart. A start the broker
/// cannot read exactly (a localized text) or an unknown boot keeps `since`.
pub(super) fn gone_since_anchored_to_boot(
    holder: &crate::session_holder::AgentProcess,
    since: i64,
    boot_ms: Option<i64>,
) -> i64 {
    let Some(boot_ms) = boot_ms.filter(|boot| *boot < since) else {
        return since;
    };
    let Some(started_ms) = crate::session_holder::lstart_epoch_ms(&holder.started) else {
        return since;
    };
    if started_ms.saturating_add(LSTART_AMBIGUITY_MS)
        < boot_ms.saturating_sub(crate::host_boot::PRE_BOOT_MARGIN_MS)
    {
        crate::phase_telemetry::add("holder_grace_anchored_to_boot", std::time::Duration::ZERO);
        boot_ms
    } else {
        since
    }
}

/// When the broker first recorded this exact holder gone, if it has. A gone
/// event for an earlier holder, or one recorded before the current binding,
/// does not count.
pub(super) fn recorded_gone_since(
    store: &crate::BrokerStore,
    session_id: i64,
    holder: &crate::session_holder::AgentProcess,
) -> Result<Option<i64>, crate::BrokerOpError> {
    let Some(gone) = store.latest_session_holder_gone_event(session_id)? else {
        return Ok(None);
    };
    let bound_id = store
        .latest_session_holder_event(session_id)?
        .map(|event| event.id)
        .unwrap_or(0);
    let same_holder = gone
        .payload_json
        .as_deref()
        .and_then(|payload| {
            serde_json::from_str::<crate::session_holder::AgentProcess>(payload).ok()
        })
        .is_some_and(|recorded| &recorded == holder);
    Ok((gone.id > bound_id && same_holder).then_some(gone.ts))
}

/// Whether the broker already persisted that the session's current holder is
/// gone, so a lease check reads the recorded grace instead of starting one.
pub(crate) fn gone_holder_recorded(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Result<bool, crate::BrokerOpError> {
    let Some(holder) = crate::session_holder::recorded_holder(store, session_id)? else {
        return Ok(false);
    };
    Ok(recorded_gone_since(store, session_id, &holder)?.is_some())
}
