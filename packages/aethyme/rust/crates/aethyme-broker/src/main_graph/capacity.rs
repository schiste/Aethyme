//! The host build unit a build holds.

use super::*;

pub(super) fn acquire_capacity(locator: &Locator) -> Result<CapacityHold, String> {
    let _span = phase_telemetry::span("main_graph_build_capacity_wait");
    let mut coordinator = crate::HostResourceCoordinator::open_default()
        .map_err(|error| format!("host capacity is unavailable: {error}"))?;
    let run_id = format!(
        "main-graph-{}-{}",
        std::process::id(),
        crate::clock::epoch_ms()
    );
    let fingerprint = {
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(locator.main_root.as_os_str().as_encoded_bytes())
        )
    };
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: run_id.clone(),
        repository: "main-graph".into(),
        worktree_fingerprint: fingerprint,
        run_id,
        ttl_seconds: 300,
        holder_pid: Some(std::process::id()),
        resources: vec![crate::resources::HostResourceRequirement {
            key: "host_build".into(),
            resource: crate::resources::HostResourceKind::Capacity {
                pool: BUILD_POOL.into(),
                units: 1,
                limit: BUILD_POOL_LIMIT,
                pressure: Some(crate::resources::CapacityPressure::Memory),
            },
        }],
    };
    let grant = coordinator
        .acquire_with_wait(&request, crate::resources::BRIEF_ACQUIRE_QUEUE_WAIT, |_| {})
        .map_err(|error| format!("no host build capacity within 5s: {error}"))?;
    Ok(CapacityHold { coordinator, grant })
}

pub(super) fn release_capacity(handle: CapacityHold) {
    let mut handle = handle;
    crate::warn_unrecorded(
        "release the main graph build capacity",
        handle.coordinator.release(
            &handle.grant.lease.lease_id,
            handle.grant.lease.generation,
            &handle.grant.ownership_token,
        ),
    );
}
