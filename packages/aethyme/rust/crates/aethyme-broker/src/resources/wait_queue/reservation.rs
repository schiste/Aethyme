//! Which waiter is reserved capacity next.

use super::*;

/// Whether registering would write: no row yet, a heartbeat due, or a changed
/// process or deadline. An attempt that would not write commits nothing, so
/// it does not wake every other waiter.
pub(in super::super) fn registration_needs_write(
    own: Option<&QueuedWaiter>,
    reserved: &[WaiterDemand],
    registration: &WaitRegistration,
    now: i64,
) -> bool {
    own.is_none_or(|own| {
        now.saturating_sub(own.heartbeat_at) >= WAITER_HEARTBEAT_REFRESH_MS
            || own.waiter_pid != Some(registration.pid)
            || own.deadline_at != registration.deadline_at
            || own.reserved() != reserved
    })
}

/// Contended resources of this request: the pools and keys named by an
/// ordinary-contention conflict (holders or earlier reservations in the way).
/// `None` when a conflict is on something the queue does not manage, such as
/// a TCP port: then the waiter reserves nothing for this attempt.
pub(in super::super) fn contended_demands(
    request: &HostResourceRequest,
    demands: &[WaiterDemand],
    conflicts: &[HostResourceConflict],
) -> Option<Vec<WaiterDemand>> {
    if conflicts
        .iter()
        .any(|conflict| conflict.kind != "capacity" && conflict.kind != "exclusive_key")
    {
        return None;
    }
    Some(
        demands
            .iter()
            .filter(|demand| {
                requirement_key_for(request, demand).is_some_and(|key| {
                    conflicts.iter().any(|conflict| {
                        conflict.code == "resource_contention" && conflict.resource_key == key
                    })
                })
            })
            .cloned()
            .collect(),
    )
}

/// What this waiter reserves after an attempt: its earlier reservations plus
/// the resources contended now (sticky), or nothing while an unqueued
/// resource blocks it. Kept in the order of `demands`.
pub(in super::super) fn next_reservation(
    demands: &[WaiterDemand],
    contended: Option<&[WaiterDemand]>,
    own: Option<&QueuedWaiter>,
) -> Vec<WaiterDemand> {
    let Some(contended) = contended else {
        return Vec::new();
    };
    let same = |a: &WaiterDemand, b: &WaiterDemand| a.kind == b.kind && a.value == b.value;
    demands
        .iter()
        .filter(|demand| {
            contended.iter().any(|other| same(demand, other))
                || own.is_some_and(|own| own.reserved().iter().any(|other| same(demand, other)))
        })
        .cloned()
        .collect()
}
