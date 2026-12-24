//! Variables given to consumers of shared environments.

use crate::environments::store::EnvironmentRecord;
use std::path::Path;

/// `AETHYME_SHARED_<NAME>_URL` / `_DIRECT_URL` / `_PORT_<COMPONENT>` for a
/// consumer, from the shared environment's reservation.
///
/// With a proxy port, `_URL` goes through the wake-on-request proxy
/// (`http://<namespace>.<route_domain>:<proxy port>`), so a consumer's request
/// during a redeploy is held rather than refused, and a parked shared
/// environment is woken by the request itself (#1274). That needs the route
/// host to resolve to loopback here (`*.localhost` does on macOS and most
/// Linux resolvers); otherwise `_URL` is the direct port, as before.
/// `_DIRECT_URL` and the ports always address the component directly.
pub fn consumer_variables(
    root: &Path,
    shared_name: &str,
    record: &EnvironmentRecord,
    proxy_port: Option<u16>,
) -> Vec<(String, String)> {
    let suffix = super::super::validate::env_suffix(shared_name);
    let mut vars = Vec::new();
    let grant = super::super::lifecycle::read_grant(
        root,
        &record.env_id,
        super::super::lifecycle::RESERVATION_GRANT,
    );
    let mut url = None;
    for component in &record.snapshot.components {
        let Some(port) = grant.as_ref().and_then(|grant| {
            grant
                .lease
                .allocations
                .iter()
                .find(|a| Some(&a.key) == component.port_key.as_ref())
                .map(|a| a.value.clone())
        }) else {
            continue;
        };
        vars.push((
            format!(
                "AETHYME_SHARED_{suffix}_PORT_{}",
                super::super::validate::env_suffix(&component.name)
            ),
            port.clone(),
        ));
        if url.is_none() || component.routed {
            url = Some(format!("http://127.0.0.1:{port}"));
        }
    }
    if let Some(url) = url {
        let proxied = proxy_port.and_then(|port| proxied_url(root, record, port));
        vars.push((format!("AETHYME_SHARED_{suffix}_DIRECT_URL"), url.clone()));
        vars.push((
            format!("AETHYME_SHARED_{suffix}_URL"),
            proxied.unwrap_or(url),
        ));
    }
    vars
}

/// The proxy URL of the shared environment's first routed component, when its
/// route host resolves to loopback on this host.
fn proxied_url(root: &Path, record: &EnvironmentRecord, proxy_port: u16) -> Option<String> {
    use std::net::ToSocketAddrs;
    record.snapshot.components.iter().find(|c| c.routed)?;
    // The alias survives blue/green flips; the namespace host is the slot's.
    let host = match super::super::routes::route_alias(root, &record.env_id) {
        Some(alias) => alias,
        None => format!(
            "{}.{}",
            record.namespace.as_deref()?,
            record.snapshot.route_domain
        ),
    };
    let loopback = (host.as_str(), proxy_port)
        .to_socket_addrs()
        .ok()?
        .any(|address| address.ip().is_loopback());
    loopback.then(|| format!("http://{host}:{proxy_port}"))
}
