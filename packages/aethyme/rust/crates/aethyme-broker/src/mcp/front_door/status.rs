use super::*;

pub(super) fn status_json(shared: &Arc<Shared>) -> Value {
    let counters = &shared.counters;
    let launches = lock(&shared.launches);
    let mut servers = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for name in shared.resolver.names() {
        let entry = launches.get(&name);
        let (kind, running, authenticated) = match entry.map(|entry| &entry.launch) {
            Some(Ok(Some(ServerLaunch::Http { upstream, .. }))) => (
                "http",
                Some(upstream.running()),
                Some(upstream.authenticated()),
            ),
            Some(Ok(Some(ServerLaunch::Stdio(connector)))) => (connector.kind(), None, None),
            _ => ("not_resolved_yet", None, None),
        };
        if authenticated == Some(false) {
            warnings.push(format!(
                "{name}: its HTTP upstream listens on an unauthenticated loopback port \
                 (explicit opt-in); any local process can reach it"
            ));
        }
        servers.push(json!({
            "name": name,
            "kind": kind,
            "upstream_running": running,
            "upstream_authenticated": authenticated,
        }));
    }
    json!({
        "schema": STATUS_SCHEMA,
        "pid": std::process::id(),
        "port": shared.port,
        "uptime_ms": elapsed_ms(shared.started),
        "sessions": lock(&shared.sessions).len(),
        "connections": shared.connections.load(Ordering::Relaxed),
        "open_files": open_files::usage(),
        "counters": {
            "requests": counters.requests.load(Ordering::Relaxed),
            "auth_refused": counters.auth_refused.load(Ordering::Relaxed),
            "refused": counters.refused.load(Ordering::Relaxed),
            "sessions_opened": counters.sessions_opened.load(Ordering::Relaxed),
            "sessions_closed": counters.sessions_closed.load(Ordering::Relaxed),
            "proxied": counters.proxied.load(Ordering::Relaxed),
            "upstream_errors": counters.upstream_errors.load(Ordering::Relaxed),
            "mcp_upstream_non_json_line":
                counters.mcp_upstream_non_json_line.load(Ordering::Relaxed),
            "mcp_upstream_unmatched_response":
                counters.mcp_upstream_unmatched_response.load(Ordering::Relaxed),
        },
        "servers": servers,
        "warnings": warnings,
    })
}

// ---------------------------------------------------------------------------
// Stdio upstreams (through the hub's multiplexer)

pub(super) fn new_session_id() -> io::Result<String> {
    Ok(super::super::secret::random_bytes()?
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect())
}
