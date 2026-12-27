//! Who holds the install pool.

use super::*;

/// The request for one install slot.
pub(crate) fn install_slot_request(
    repository: &str,
    session_id: i64,
    worktree: &Path,
    limit: u32,
) -> HostResourceRequest {
    use sha2::{Digest, Sha256};
    static NEXT_ATTEMPT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let attempt = NEXT_ATTEMPT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    let run_id = format!("prepare-install-s{session_id}");
    HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("{run_id}-{}-{now}-{attempt}", std::process::id()),
        repository: repository.to_owned(),
        worktree_fingerprint: format!(
            "{:x}",
            Sha256::digest(worktree.to_string_lossy().as_bytes())
        ),
        run_id,
        ttl_seconds: INSTALL_SLOT_TTL_SECONDS,
        holder_pid: Some(std::process::id()),
        resources: vec![HostResourceRequirement {
            key: "preparation_install".into(),
            resource: HostResourceKind::Capacity {
                pool: INSTALL_POOL.into(),
                units: 1,
                limit,
                pressure: Some(CapacityPressure::Memory),
            },
        }],
    }
}

/// Active install leases in `lanes` other than `except`.
pub(crate) fn install_holders(
    coordinator: &HostResourceCoordinator,
    except: Option<&str>,
    lanes: &[InstallLane],
) -> usize {
    coordinator
        .list(false)
        .map(|leases| {
            leases
                .iter()
                .filter(|lease| lease.state == crate::HostLeaseState::Active)
                .filter(|lease| Some(lease.lease_id.as_str()) != except)
                .filter(|lease| {
                    lease.allocations.iter().any(|allocation| {
                        allocation.kind == "capacity"
                            && InstallLane::of_pool(&allocation.value)
                                .is_some_and(|lane| lanes.contains(&lane))
                    })
                })
                .count()
        })
        .unwrap_or(0)
}

/// The limit of the installs holding the ordinary pool now, if any hold it.
/// The short lane's limit is not it.
pub(crate) fn active_pool_limit(coordinator: &HostResourceCoordinator) -> Option<u32> {
    coordinator.list(false).ok()?.iter().find_map(|lease| {
        (lease.state == crate::HostLeaseState::Active)
            .then(|| {
                lease.allocations.iter().find_map(|allocation| {
                    (allocation.kind == "capacity" && allocation.value == INSTALL_POOL)
                        .then_some(allocation.capacity_limit)
                        .flatten()
                })
            })
            .flatten()
    })
}

/// The lane of `lease_id`, when it is an active install lease.
pub(super) fn active_install_lease(
    coordinator: &HostResourceCoordinator,
    lease_id: &str,
) -> Option<InstallLane> {
    coordinator
        .list(false)
        .ok()?
        .iter()
        .filter(|lease| lease.lease_id == lease_id && lease.state == crate::HostLeaseState::Active)
        .flat_map(|lease| lease.allocations.iter())
        .filter(|allocation| allocation.kind == "capacity")
        .find_map(|allocation| InstallLane::of_pool(&allocation.value))
}
