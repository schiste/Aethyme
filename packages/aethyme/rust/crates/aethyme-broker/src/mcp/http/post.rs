use super::*;

/// Send one message and route every reply to the agent.
pub(super) fn post(shared: &Shared, message: &Value) {
    let request_id = (jsonrpc::kind(message) == Kind::Request)
        .then(|| message.get("id").cloned())
        .flatten();
    if let Some(id) = &request_id {
        lock(&shared.pending).insert(id.to_string(), id.clone());
    }
    let mut headers = shared.headers("application/json, text/event-stream");
    headers.push(("Content-Type", "application/json".to_string()));
    let body = serde_json::to_vec(message).unwrap_or_default();
    // Only a request still waiting gets an error: never a second answer.
    let fail = |text: &str| {
        if let Some(id) = &request_id
            && lock(&shared.pending).remove(&id.to_string()).is_some()
        {
            shared.emit(&jsonrpc::retryable_error(id.clone(), text));
        }
    };
    let mut response = match request(
        &shared.target,
        "POST",
        &headers,
        Some(&body),
        Some(shared.idle),
    ) {
        Ok(response) => response,
        Err(error) => {
            fail(&format!("the MCP server did not answer: {error}"));
            return;
        }
    };
    let is_initialize = message.get("method").and_then(Value::as_str) == Some("initialize");
    if is_initialize && let Some(id) = response.header("mcp-session-id") {
        lock(&shared.session).id = Some(id.to_string());
    }
    let initialized = !is_initialize && lock(&shared.session).id.is_some();
    match response.status {
        200 | 201 => {
            let event_stream = response
                .header("content-type")
                .is_some_and(|value| value.starts_with("text/event-stream"));
            let deliver = |reply: Value| {
                if is_initialize
                    && let Some(version) = reply
                        .pointer("/result/protocolVersion")
                        .and_then(Value::as_str)
                {
                    lock(&shared.session).protocol = Some(version.to_string());
                }
                shared.emit(&reply);
            };
            if event_stream {
                if let Err(error) = sse_messages(&mut response.body, deliver) {
                    fail(&format!(
                        "the MCP server's event stream broke ({error}); retry"
                    ));
                }
            } else {
                match read_body(&mut response.body) {
                    Err(error) => fail(&format!("the MCP server's reply broke ({error}); retry")),
                    Ok(text) => match serde_json::from_slice::<Value>(&text) {
                        Ok(Value::Array(replies)) => replies.into_iter().for_each(deliver),
                        Ok(reply) if !reply.is_null() => deliver(reply),
                        _ => {}
                    },
                }
            }
            // A reply that never came (an empty stream) still gets an answer.
            if let Some(id) = &request_id
                && lock(&shared.pending).contains_key(&id.to_string())
            {
                fail("the MCP server sent no reply; retry");
            }
        }
        202 => {}
        404 if initialized => {
            shared.lose("session_expired");
            fail("the MCP server ended this session; restart the server");
        }
        401 | 403 if initialized => {
            shared.lose("unauthorized");
            fail("the MCP server no longer accepts this session; restart the server");
        }
        status => fail(&format!("the MCP server answered HTTP {status}")),
    }
}

/// Listen for server-initiated messages on a `GET` stream, if offered.
pub(super) fn listen_stream(shared: &Shared) {
    let headers = shared.headers("text/event-stream");
    let Ok(mut response) = request(&shared.target, "GET", &headers, None, None) else {
        return;
    };
    if response.status != 200 {
        return;
    }
    let _streamed = sse_messages(&mut response.body, |message| shared.emit(&message));
}
