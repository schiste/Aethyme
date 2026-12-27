use super::*;

// ---------------------------------------------------------------------------
// HTTP upstreams (proxy)

pub(super) fn proxy_request(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    upstream: &Arc<dyn HttpUpstream>,
) -> Result<(), Refusal> {
    if !matches!(request.method.as_str(), "POST" | "GET" | "DELETE") {
        return Err(refusal(405, "method_not_allowed", "POST, GET or DELETE"));
    }
    shared.track(server, 1);
    let outcome = proxy_once(shared, stream, request, server, upstream);
    shared.track(server, -1);
    outcome
}
