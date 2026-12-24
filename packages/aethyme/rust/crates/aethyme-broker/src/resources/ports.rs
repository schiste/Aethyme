//! Port ranges and recovery advice.

use super::*;

pub(super) fn parse_port_range(value: &str) -> Option<(u16, u16)> {
    let (start, end) = value.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?))
}

pub(super) fn any_port_bindable(value: &str) -> bool {
    let Some((start, end)) = parse_port_range(value) else {
        return false;
    };
    (start..=end)
        .any(|port| TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)).is_ok())
}

pub(super) fn blocker_recovery(
    conflict: &HostResourceConflict,
    leases: &[HostResourceLease],
) -> String {
    if conflict.kind == "capacity" && conflict.code == ORPHANED_HOLDER_CONFLICT_CODE {
        return conflict.reason.clone();
    }
    if conflict.code == "capacity_policy_mismatch" {
        return "use one limit for this pool throughout the request and match any existing holder; waiting cannot change policy".into();
    }
    if let Some(lease) = leases.iter().find(|lease| {
        lease
            .holder_pid
            .is_some_and(|pid| holder_process_is_gone(i64::from(pid)))
    }) {
        let holder = lease.holder_pid.map_or_else(
            || "holder PID unknown".into(),
            |pid| format!("holder PID {pid}"),
        );
        return format!(
            "holder process for lease {} ({holder}) is gone; review cleanup, then run `aethyme broker advanced resources reconcile {} --confirm {}`",
            lease.lease_id, lease.lease_id, lease.generation
        );
    }
    "ordinary contention; wait for the holder to release the lease and retry the same request"
        .into()
}
