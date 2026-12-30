//! Conflicts with those ahead, and the queue report.

use super::*;

/// Ordinary-contention conflicts that exist only because earlier waiters are
/// queued for the same resources. Resources the plan already refused are not
/// repeated.
pub(in super::super) fn queue_conflicts(
    request: &HostResourceRequest,
    demands: &[WaiterDemand],
    occupied: &[Occupied],
    ahead: &[&QueuedWaiter],
    existing: &[HostResourceConflict],
) -> Vec<HostResourceConflict> {
    let mut conflicts = Vec::new();
    for demand in demands {
        let Some(key) = requirement_key_for(request, demand) else {
            continue;
        };
        if existing.iter().any(|conflict| conflict.resource_key == key) {
            continue;
        }
        let earlier = ahead
            .iter()
            .filter(|waiter| waiter.shares(demand))
            .collect::<Vec<_>>();
        if earlier.is_empty() {
            continue;
        }
        if demand.kind == "capacity" {
            let pool = demand.value.as_str();
            // Against the smallest declared limit: a request with a larger
            // limit must not overbook a pool earlier waiters reserved.
            let limit = u64::from(
                earlier
                    .iter()
                    .filter_map(|waiter| waiter.limit_on(pool))
                    .chain(demand.limit)
                    .min()
                    .unwrap_or(0),
            );
            let requested = demand.units.unwrap_or(0);
            let used = allocated_units(occupied, pool);
            let reserved = earlier
                .iter()
                .map(|waiter| waiter.units_on(pool))
                .fold(0, u64::saturating_add);
            if used.saturating_add(reserved).saturating_add(requested) > limit
                && !passing::may_pass(demand, limit, occupied, &earlier)
            {
                conflicts.push(conflict(
                    "resource_contention",
                    key,
                    "capacity",
                    format!("{pool}:{requested}/{limit}"),
                    &format!(
                        "pool has {used}/{limit} units allocated and {reserved} unit(s) reserved for {} earlier waiting request(s); this bundle requests {requested} units and waits its turn",
                        earlier.len()
                    ),
                    occupied
                        .iter()
                        .find(|o| o.kind == "capacity" && o.value == pool)
                        .map(|o| o.lease_id.clone()),
                ));
            }
        } else {
            conflicts.push(conflict(
                "resource_contention",
                key,
                "exclusive_key",
                demand.value.clone(),
                &format!(
                    "exclusive key is demanded by {} earlier waiting request(s); this bundle waits its turn",
                    earlier.len()
                ),
                None,
            ));
        }
    }
    conflicts
}

pub(in super::super) fn queue_report(
    demands: &[WaiterDemand],
    occupied: &[Occupied],
    live: &[QueuedWaiter],
    own: Option<&QueuedWaiter>,
    ahead: &[&QueuedWaiter],
    now: i64,
) -> HostResourceQueueReport {
    let behind = |demand: &WaiterDemand| {
        own.map_or(0, |own| {
            live.iter()
                .filter(|waiter| waiter.request_id != own.request_id)
                .filter(|waiter| waiter.arrival() > own.arrival() && waiter.shares(demand))
                .count()
        })
    };
    let resources = demands
        .iter()
        .map(|demand| {
            let earlier = ahead
                .iter()
                .filter(|waiter| waiter.shares(demand))
                .collect::<Vec<_>>();
            let holders = occupied
                .iter()
                .filter(|o| o.kind == demand.kind && o.value == demand.value)
                .map(|o| HostResourceQueueHolder {
                    lease_id: o.lease_id.clone(),
                    generation: u64::try_from(o.generation).unwrap_or(0),
                    units: o.units,
                    holder_pid: o.holder_pid.and_then(|pid| u32::try_from(pid).ok()),
                })
                .collect::<Vec<_>>();
            HostResourceQueueStanding {
                kind: demand.kind.clone(),
                resource: demand.value.clone(),
                waiters_ahead: u32::try_from(earlier.len()).unwrap_or(u32::MAX),
                waiters_behind: u32::try_from(behind(demand)).unwrap_or(u32::MAX),
                units_ahead: if demand.kind == "capacity" {
                    earlier
                        .iter()
                        .map(|waiter| waiter.units_on(&demand.value))
                        .fold(0, u64::saturating_add)
                } else {
                    0
                },
                units_requested: demand.units.unwrap_or(1),
                units_allocated: if demand.kind == "capacity" {
                    allocated_units(occupied, &demand.value)
                } else {
                    holders.len() as u64
                },
                limit: demand.limit,
                holders,
            }
        })
        .collect();
    let position = ahead
        .iter()
        .filter(|waiter| waiter.shares_any(demands))
        .count();
    HostResourceQueueReport {
        schema: QUEUE_REPORT_SCHEMA.into(),
        queued: own.is_some(),
        position: u32::try_from(position).unwrap_or(u32::MAX),
        enqueued_at: own.map(|own| own.enqueued_at),
        waited_ms: own.map_or(0, |own| {
            u64::try_from(now.saturating_sub(own.enqueued_at)).unwrap_or(0)
        }),
        times_skipped: own.map_or(0, |own| own.times_skipped),
        resources,
    }
}
