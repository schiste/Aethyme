use super::*;

/// What one `initialize` sent without the token showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// 401 or 403: the token is required.
    Enforced,
    /// A 2xx carrying a JSON-RPC result: the token is ignored.
    NotEnforced,
    /// Anything else (other statuses, a 2xx with an error or nothing, a
    /// failed or silent request); why.
    Inconclusive(String),
}

impl Probe {
    /// The refusal reason, when the server is not used.
    pub fn refusal(&self) -> Option<String> {
        match self {
            Self::Enforced => None,
            Self::NotEnforced => Some(TOKEN_NOT_ENFORCED.to_string()),
            Self::Inconclusive(_) => Some(TOKEN_PROBE_INCONCLUSIVE.to_string()),
        }
    }
}

/// Judge a probe from its status and the JSON-RPC messages of its body
/// (`None` when the body could not be read).
pub fn probe_verdict(status: u16, replies: Option<&[Value]>) -> Probe {
    match status {
        401 | 403 => Probe::Enforced,
        200..=299 => match replies {
            Some(replies) if replies.iter().any(|reply| reply.get("result").is_some()) => {
                Probe::NotEnforced
            }
            Some(replies) if replies.iter().any(|reply| reply.get("error").is_some()) => {
                Probe::Inconclusive(format!("http_{status}_with_error"))
            }
            _ => Probe::Inconclusive(format!("http_{status}_without_result")),
        },
        status => Probe::Inconclusive(format!("http_{status}")),
    }
}

/// Send one well-formed `initialize` without the token, as the bridge would
/// send it otherwise (same path, `Accept` and protocol header), and judge
/// the answer. Any session it created is deleted.
pub fn probe_token(port: u16, path: &str) -> Probe {
    let Some(target) = parse_url(&url(port, path)) else {
        return Probe::Inconclusive("invalid_url".into());
    };
    let probe = serde_json::json!({
        "jsonrpc": "2.0", "id": "aethyme-token-probe", "method": "initialize",
        "params": {"protocolVersion": PROBE_PROTOCOL, "capabilities": {},
                   "clientInfo": {"name": "aethyme-mcp-hub", "version": "1"}},
    });
    let body = serde_json::to_vec(&probe).unwrap_or_default();
    let headers = [
        ("Accept", "application/json, text/event-stream".to_string()),
        ("Content-Type", "application/json".to_string()),
        ("MCP-Protocol-Version", PROBE_PROTOCOL.to_string()),
    ];
    let mut response = match request(
        &target,
        "POST",
        &headers,
        Some(&body),
        Some(Duration::from_secs(10)),
    ) {
        Ok(response) => response,
        Err(error) => return Probe::Inconclusive(format!("request_failed:{:?}", error.kind())),
    };
    let session = response.header("mcp-session-id").map(str::to_string);
    let replies: Option<Vec<Value>> = if !(200..300).contains(&response.status) {
        Some(Vec::new())
    } else if response
        .header("content-type")
        .is_some_and(|value| value.starts_with("text/event-stream"))
    {
        let mut messages = Vec::new();
        sse_messages(&mut response.body, |message| messages.push(message))
            .ok()
            .map(|()| messages)
    } else {
        read_body(&mut response.body)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|reply| match reply {
                Value::Array(replies) => replies,
                reply => vec![reply],
            })
    };
    if let Some(id) = session {
        let _deleted = request(
            &target,
            "DELETE",
            &[("Mcp-Session-Id", id)],
            None,
            Some(Duration::from_secs(5)),
        );
    }
    probe_verdict(response.status, replies.as_deref())
}
