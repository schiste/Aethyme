//! Queue conflicts and orphaned holders.

use super::*;

/// Add arrival-order conflicts when every existing conflict is ordinary
/// contention. A refusal waiting cannot resolve is reported unchanged.
pub(super) fn append_queue_conflicts(
    request: &HostResourceRequest,
    occupied: &[Occupied],
    ahead: &[&wait_queue::QueuedWaiter],
    conflicts: &mut Vec<HostResourceConflict>,
) {
    if conflicts
        .iter()
        .any(|conflict| conflict.code != "resource_contention")
    {
        return;
    }
    let demands = wait_queue::request_demands(request);
    let queued = wait_queue::queue_conflicts(request, &demands, occupied, ahead, conflicts);
    conflicts.extend(queued);
}

pub(super) fn quarantine_conflicting_orphaned_holders(
    tx: &rusqlite::Transaction<'_>,
    now: i64,
    conflicts: &[HostResourceConflict],
    occupied: &[Occupied],
) -> Result<(), HostResourceError> {
    for conflict in conflicts
        .iter()
        .filter(|conflict| conflict.code == ORPHANED_HOLDER_CONFLICT_CODE)
    {
        let Some(lease_id) = conflict.owning_lease.as_deref() else {
            continue;
        };
        let Some(holder) = occupied.iter().find(|owner| {
            owner.lease_id == lease_id
                && owner.kind == "exclusive_key"
                && owner.holder_gone
                && owner.holder_pid.is_some()
        }) else {
            continue;
        };
        let Some(holder_pid) = holder.holder_pid else {
            continue;
        };
        tx.execute(
            "UPDATE resource_leases SET state='quarantined',updated_at=?4 \
             WHERE lease_id=?1 AND generation=?2 AND holder_pid=?3 AND state='active'",
            params![lease_id, holder.generation, holder_pid, now],
        )?;
    }
    Ok(())
}

pub(super) fn mark_orphaned_holder_conflicts(
    conflicts: &mut [HostResourceConflict],
    occupied: &[Occupied],
) {
    for conflict in conflicts {
        if conflict.kind != "exclusive_key" {
            continue;
        }
        let Some(holder) = occupied.iter().find(|owner| {
            owner.kind == "exclusive_key" && owner.value == conflict.requested && owner.holder_gone
        }) else {
            continue;
        };

        conflict.code = ORPHANED_HOLDER_CONFLICT_CODE.into();
        conflict.owning_lease = Some(holder.lease_id.clone());
        let pid = holder.holder_pid.map_or_else(
            || "holder PID unknown".into(),
            |pid| format!("holder PID {pid}"),
        );
        conflict.reason = format!(
            "exclusive key is held by lease {} ({pid}) whose holder process is gone; \
             waiting cannot release it, review cleanup and run aethyme broker \
             advanced resources reconcile {} --confirm {}",
            holder.lease_id, holder.lease_id, holder.generation
        );
    }
}
