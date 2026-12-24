use super::*;

pub(super) fn respond_refusal(stream: &mut TcpStream, refused: &Refusal) -> io::Result<()> {
    let mut extra = Vec::new();
    if refused.status == 401 {
        extra.push(("WWW-Authenticate".to_string(), "Bearer".to_string()));
    }
    if refused.status == 405 {
        extra.push(("Allow".to_string(), "POST, DELETE".to_string()));
    }
    let body = json!({"error": refused.code, "message": refused.message});
    respond_json(stream, refused.status, &extra, body.to_string().as_bytes())
}

pub(super) fn handle_connection(shared: &Arc<Shared>, mut stream: TcpStream) {
    if stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err() {
        return;
    }
    let _span = crate::phase_telemetry::span("mcp_front_door_route");
    shared.counters.requests.fetch_add(1, Ordering::Relaxed);
    *lock(&shared.last_request) = Instant::now();
    let outcome = match read_request(&stream, &|request| precheck(shared, request)) {
        Ok(request) => dispatch(shared, &mut stream, &request),
        Err(refused) => Err(refused),
    };
    if let Err(refused) = outcome {
        if refused.status == 401 {
            shared.counters.auth_refused.fetch_add(1, Ordering::Relaxed);
            crate::phase_telemetry::add("mcp_front_door_auth_refused", Duration::ZERO);
            shared.event(
                "-",
                "auth_refused",
                Some(refused.code),
                BTreeMap::new(),
                true,
            );
        } else {
            shared.counters.refused.fetch_add(1, Ordering::Relaxed);
            crate::phase_telemetry::add("mcp_front_door_request_refused", Duration::ZERO);
            if matches!(refused.status, 403 | 404) {
                shared.event(
                    "-",
                    "request_refused",
                    Some(refused.code),
                    BTreeMap::new(),
                    true,
                );
            }
        }
        answered(respond_refusal(&mut stream, &refused));
    }
}
