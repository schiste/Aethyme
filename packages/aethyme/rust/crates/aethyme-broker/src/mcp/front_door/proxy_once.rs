use super::*;

pub(super) fn proxy_once(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    upstream: &Arc<dyn HttpUpstream>,
) -> Result<(), Refusal> {
    let started = Instant::now();
    let was_running = upstream.running();
    let address = upstream.ensure_running().map_err(|reason| {
        shared
            .counters
            .upstream_errors
            .fetch_add(1, Ordering::Relaxed);
        shared.event(
            server,
            "upstream_failed",
            Some(&reason),
            BTreeMap::new(),
            true,
        );
        refusal(
            503,
            "upstream_unavailable",
            format!("the server did not start: {reason}"),
        )
    })?;
    if !was_running {
        shared.event(
            server,
            "upstream_started",
            None,
            BTreeMap::from([("upstream_start".to_string(), elapsed_ms(started))]),
            false,
        );
    }
    let target = Target {
        address: SocketAddr::from((Ipv4Addr::LOCALHOST, address.port)),
        path: if address.path.is_empty() {
            DEFAULT_PATH.to_string()
        } else {
            address.path.clone()
        },
    };
    // Only these cross to the upstream: never the client's Authorization,
    // cookies or Origin.
    let mut headers: Vec<(&str, String)> = Vec::new();
    for (wire, lower) in [
        ("Content-Type", "content-type"),
        ("Accept", "accept"),
        ("Mcp-Session-Id", "mcp-session-id"),
        ("MCP-Protocol-Version", "mcp-protocol-version"),
        ("Last-Event-ID", "last-event-id"),
    ] {
        if let Some(value) = request.header(lower) {
            headers.push((wire, value.to_string()));
        }
    }
    if let Some(token) = &address.bearer {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    let body = (request.method == "POST").then_some(request.body.as_slice());
    // A GET event stream has no idle bound; everything else does.
    let idle = (request.method != "GET").then_some(REQUEST_TIMEOUT);
    let response =
        http::request(&target, &request.method, &headers, body, idle).map_err(|error| {
            shared
                .counters
                .upstream_errors
                .fetch_add(1, Ordering::Relaxed);
            refusal(
                502,
                "upstream_error",
                format!("the upstream did not answer ({:?})", error.kind()),
            )
        })?;
    shared.counters.proxied.fetch_add(1, Ordering::Relaxed);
    let mut out_headers: Vec<(String, String)> = Vec::new();
    for (wire, lower) in [
        ("Content-Type", "content-type"),
        ("Mcp-Session-Id", "mcp-session-id"),
        ("MCP-Protocol-Version", "mcp-protocol-version"),
        ("Cache-Control", "cache-control"),
    ] {
        if let Some(value) = response.header(lower) {
            out_headers.push((wire.to_string(), value.to_string()));
        }
    }
    let chunked = response
        .header("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let length = if chunked {
        None
    } else {
        response
            .header("content-length")
            .and_then(|value| value.parse::<usize>().ok())
    };
    let status = response.status;
    if write_head(stream, status, &out_headers, length).is_err() {
        return Ok(());
    }
    let mut body = response.body;
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        match body.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if stream.write_all(&buffer[..read]).is_err() || stream.flush().is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}
