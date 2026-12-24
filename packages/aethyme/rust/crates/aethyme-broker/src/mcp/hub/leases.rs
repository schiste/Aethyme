use super::*;

pub(super) fn register_lease(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    pid: u32,
    generation: u64,
) -> Result<Option<Lease>, String> {
    if !hub.config.register_leases {
        return Ok(None);
    }
    let hub_pid = std::process::id();
    let name = lease_request_name(hub_pid, &upstream.key_short, generation, pid);
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: name.clone(),
        repository: "aethyme-mcp-hub".into(),
        worktree_fingerprint: format!("upstream-{pid}"),
        run_id: format!("mcp-hub-{hub_pid}"),
        ttl_seconds: 86_400,
        holder_pid: Some(hub_pid),
        resources: vec![crate::HostResourceRequirement {
            key: "upstream".into(),
            resource: crate::HostResourceKind::ExclusiveKey { name },
        }],
    };
    crate::HostResourceCoordinator::open_default()
        .and_then(|mut coordinator| coordinator.acquire(&request))
        .map(|grant| {
            Some(Lease {
                lease_id: grant.lease.lease_id,
                generation: grant.lease.generation,
                token: grant.ownership_token,
            })
        })
        .map_err(|error| {
            eprintln!(
                "aethyme mcp hub: {}: the upstream could not be registered as a host lease, so \
                 its key is not shared: {error}",
                upstream.spec.name
            );
            "lease_unavailable".to_string()
        })
}

pub(super) fn release_lease(lease: Option<Lease>) {
    let Some(lease) = lease else {
        return;
    };
    crate::warn_unrecorded(
        "release an MCP upstream lease",
        crate::HostResourceCoordinator::open_default().and_then(|mut coordinator| {
            coordinator.release(&lease.lease_id, lease.generation, &lease.token)
        }),
    );
}
