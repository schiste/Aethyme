use super::*;

pub(super) fn stdio_request(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    connector: &Arc<dyn StdioConnector>,
) -> Result<(), Refusal> {
    match request.method.as_str() {
        "POST" => {}
        "DELETE" => {
            let id = request
                .header("mcp-session-id")
                .ok_or_else(|| refusal(400, "missing_session", "Mcp-Session-Id is required"))?;
            let session = session_for(shared, id, server)?;
            drop(session);
            shared.drop_session(id);
            answered(respond(stream, 204, &[], b""));
            return Ok(());
        }
        _ => {
            return Err(refusal(
                405,
                "no_event_stream",
                "this server offers no server-initiated stream; POST requests only",
            ));
        }
    }
    let message: Value = serde_json::from_slice(&request.body)
        .map_err(|_| refusal(400, "bad_json", "the body is not one JSON-RPC message"))?;
    if !message.is_object() {
        return Err(refusal(
            400,
            "batch_unsupported",
            "send one JSON-RPC message per request",
        ));
    }
    let kind = jsonrpc::kind(&message);
    let method = message.get("method").and_then(Value::as_str);
    let Some(id) = request.header("mcp-session-id") else {
        if kind == Kind::Request && method == Some("initialize") {
            return open_session(shared, stream, request, server, connector);
        }
        return Err(refusal(
            400,
            "missing_session",
            "initialize first; Mcp-Session-Id is required",
        ));
    };
    let session = session_for(shared, id, server)?;
    *lock(&session.last_used) = Instant::now();
    match kind {
        Kind::Notification | Kind::Response => {
            if write_line(&session, &request.body).is_err() {
                shared.drop_session(id);
                return Err(refusal(
                    404,
                    "session_lost",
                    "the session ended; initialize again",
                ));
            }
            answered(respond(stream, 202, &[], b""));
            Ok(())
        }
        Kind::Request => {
            let request_id = message.get("id").cloned().unwrap_or(Value::Null);
            let answer = round_trip(&session, &request.body, &request_id);
            match answer {
                Ok(reply) => {
                    answered(respond_json(stream, 200, &[], &reply));
                }
                Err(reason) => {
                    shared.drop_session(id);
                    let reply = jsonrpc::retryable_error(request_id, &reason);
                    answered(respond_json(stream, 200, &[], reply.to_string().as_bytes()));
                }
            }
            Ok(())
        }
        Kind::Invalid => Err(refusal(400, "invalid_message", "not a JSON-RPC message")),
    }
}

pub(super) fn session_for(
    shared: &Shared,
    id: &str,
    server: &str,
) -> Result<Arc<StdioSession>, Refusal> {
    let session = lock(&shared.sessions).get(id).cloned();
    match session {
        Some(session) if session.server == server && !session.closed.load(Ordering::Acquire) => {
            Ok(session)
        }
        _ => Err(refusal(
            404,
            "unknown_session",
            "the session does not exist; initialize again",
        )),
    }
}

pub(super) fn write_line(session: &StdioSession, body: &[u8]) -> io::Result<()> {
    let mut writer = lock(&session.writer);
    writer.write_all(body)?;
    writer.write_all(b"\n")?;
    writer.flush()
}
