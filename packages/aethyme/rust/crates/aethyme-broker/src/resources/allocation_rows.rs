//! Building allocations and conflicts from leases.

use super::*;

pub(super) fn allocation(
    key: &str,
    kind: &str,
    value: String,
    units: Option<u32>,
    limit: Option<u32>,
) -> HostResourceAllocation {
    HostResourceAllocation {
        key: key.into(),
        kind: kind.into(),
        value,
        units,
        capacity_limit: limit,
    }
}

pub(super) fn conflict(
    code: &str,
    key: &str,
    kind: &str,
    requested: String,
    reason: &str,
    owner: Option<String>,
) -> HostResourceConflict {
    HostResourceConflict {
        code: code.into(),
        resource_key: key.into(),
        kind: kind.into(),
        requested,
        reason: reason.into(),
        owning_lease: owner,
    }
}

pub(super) fn leases_for_conflict(
    conflict: &HostResourceConflict,
    leases: &[HostResourceLease],
) -> Vec<HostResourceLease> {
    let matches = leases.iter().filter(|lease| {
        lease.allocations.iter().any(|allocation| {
            if allocation.kind != conflict.kind {
                return false;
            }
            match conflict.kind.as_str() {
                "capacity" => conflict
                    .requested
                    .split_once(':')
                    .is_some_and(|(pool, _)| allocation.value == pool),
                "exclusive_key" => allocation.value == conflict.requested,
                "tcp_port" => parse_port_range(&conflict.requested).is_some_and(|(start, end)| {
                    allocation
                        .value
                        .parse::<u16>()
                        .is_ok_and(|port| (start..=end).contains(&port))
                }),
                _ => false,
            }
        })
    });
    let mut selected = matches.cloned().collect::<Vec<_>>();
    if let Some(owner) = conflict.owning_lease.as_deref()
        && !selected.iter().any(|lease| lease.lease_id == owner)
        && let Some(lease) = leases.iter().find(|lease| lease.lease_id == owner)
    {
        selected.push(lease.clone());
    }
    selected
}

pub(super) fn host_resource_holder(lease: &HostResourceLease) -> HostResourceHolder {
    HostResourceHolder {
        lease_id: lease.lease_id.clone(),
        generation: lease.generation,
        run_id: lease.run_id.clone(),
        repository: lease.repository.clone(),
        worktree_fingerprint: lease.worktree_fingerprint.clone(),
        state: lease.state,
        holder_pid: lease.holder_pid,
        process_alive: lease
            .holder_pid
            .map(|pid| !holder_process_is_gone(i64::from(pid))),
        expires_at: lease.expires_at,
    }
}
