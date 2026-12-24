//! A request's demands and the queue ahead of it.

use super::*;

pub(in super::super) fn request_demands(request: &HostResourceRequest) -> Vec<WaiterDemand> {
    let mut capacity = BTreeMap::<&str, (u64, u32)>::new();
    let mut keys = BTreeSet::<&str>::new();
    for requirement in &request.resources {
        match &requirement.resource {
            HostResourceKind::Capacity {
                pool, units, limit, ..
            } => {
                let entry = capacity.entry(pool.as_str()).or_insert((0, *limit));
                entry.0 = entry.0.saturating_add(u64::from(*units));
            }
            HostResourceKind::ExclusiveKey { name } => {
                keys.insert(name.as_str());
            }
            HostResourceKind::Namespace { .. } | HostResourceKind::TcpPort { .. } => {}
        }
    }
    capacity
        .into_iter()
        .map(|(pool, (units, limit))| WaiterDemand {
            kind: "capacity".into(),
            value: pool.into(),
            units: Some(units),
            limit: Some(limit),
        })
        .chain(keys.into_iter().map(|name| WaiterDemand {
            kind: "exclusive_key".into(),
            value: name.into(),
            units: None,
            limit: None,
        }))
        .collect()
}

/// This request's own live row, if any, and the live waiters ahead of it. A
/// request without a row is behind every live waiter.
pub(in super::super) fn split_queue<'a>(
    live: &'a [QueuedWaiter],
    request_id: &str,
) -> (Option<&'a QueuedWaiter>, Vec<&'a QueuedWaiter>) {
    let own = live.iter().find(|waiter| waiter.request_id == request_id);
    let ahead = live
        .iter()
        .filter(|waiter| waiter.request_id != request_id)
        .filter(|waiter| own.is_none_or(|own| waiter.arrival() < own.arrival()))
        .collect();
    (own, ahead)
}

pub(super) fn requirement_key_for<'a>(
    request: &'a HostResourceRequest,
    demand: &WaiterDemand,
) -> Option<&'a str> {
    request
        .resources
        .iter()
        .find(|requirement| match &requirement.resource {
            HostResourceKind::Capacity { pool, .. } => {
                demand.kind == "capacity" && *pool == demand.value
            }
            HostResourceKind::ExclusiveKey { name } => {
                demand.kind == "exclusive_key" && *name == demand.value
            }
            HostResourceKind::Namespace { .. } | HostResourceKind::TcpPort { .. } => false,
        })
        .map(|requirement| requirement.key.as_str())
}

pub(super) fn allocated_units(occupied: &[Occupied], pool: &str) -> u64 {
    occupied
        .iter()
        .filter(|o| o.kind == "capacity" && o.value == pool)
        .filter_map(|o| o.units)
        .fold(0, |total, units| total.saturating_add(u64::from(units)))
}
