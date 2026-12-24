use super::*;

pub(super) fn dispatch(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
) -> Result<(), Refusal> {
    if request.path == STATUS_PATH {
        if request.method != "GET" {
            return Err(refusal(405, "method_not_allowed", "GET only"));
        }
        let body = status_json(shared).to_string();
        answered(respond_json(stream, 200, &[], body.as_bytes()));
        return Ok(());
    }
    let Some(name) = request.path.strip_prefix(MCP_PREFIX) else {
        return Err(refusal(404, "not_found", "no such endpoint"));
    };
    if !valid_server_name(name) {
        return Err(refusal(404, "not_found", "no such server"));
    }
    let launch = match shared.launch(name) {
        Ok(Some(launch)) => launch,
        Ok(None) => return Err(refusal(404, "unknown_server", "no such shared server")),
        Err(reason) => {
            return Err(refusal(
                503,
                "server_unavailable",
                format!("the server cannot be served: {reason}"),
            ));
        }
    };
    match launch {
        ServerLaunch::Stdio(connector) => stdio_request(shared, stream, request, name, &connector),
        ServerLaunch::Http { upstream, .. } => {
            proxy_request(shared, stream, request, name, &upstream)
        }
    }
}
