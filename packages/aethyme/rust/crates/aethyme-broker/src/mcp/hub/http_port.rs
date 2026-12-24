use super::*;

/// A loopback port for an HTTP upstream: a `tcp_port` lease from the host
/// resource registry (or, with leases off in tests, any free port).
pub(super) fn allocate_port(
    hub: &Arc<Hub>,
    upstream: &Upstream,
) -> Result<(u16, Option<Lease>), String> {
    if !hub.config.register_leases {
        return http::free_port()
            .map(|port| (port, None))
            .map_err(|error| format!("port_unavailable:{:?}", error.kind()));
    }
    let hub_pid = std::process::id();
    let name = format!(
        "mcp-http-{hub_pid}-{}-{}",
        upstream.key_short,
        telemetry::now_ms()
    );
    let request = crate::HostResourceRequest {
        schema_version: crate::HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: name.clone(),
        repository: "aethyme-mcp-hub".into(),
        worktree_fingerprint: format!("http-{}", upstream.key_short),
        run_id: format!("mcp-hub-{hub_pid}"),
        ttl_seconds: 86_400,
        holder_pid: Some(hub_pid),
        resources: vec![crate::HostResourceRequirement {
            key: "port".into(),
            resource: crate::HostResourceKind::TcpPort {
                start: HTTP_PORTS.0,
                end: HTTP_PORTS.1,
            },
        }],
    };
    let grant = crate::HostResourceCoordinator::open_default()
        .and_then(|mut coordinator| coordinator.acquire(&request))
        .map_err(|error| {
            eprintln!(
                "aethyme mcp hub: {}: no loopback port could be leased, so the server is not \
                 shared: {error}",
                upstream.spec.name
            );
            "port_unavailable".to_string()
        })?;
    let port = grant
        .lease
        .allocations
        .iter()
        .find(|allocation| allocation.kind == "tcp_port")
        .and_then(|allocation| allocation.value.parse::<u16>().ok());
    let lease = Lease {
        lease_id: grant.lease.lease_id,
        generation: grant.lease.generation,
        token: grant.ownership_token,
    };
    match port {
        Some(port) => Ok((port, Some(lease))),
        None => {
            release_lease(Some(lease));
            Err("port_unavailable".into())
        }
    }
}
