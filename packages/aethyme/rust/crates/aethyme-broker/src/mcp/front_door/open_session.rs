use super::*;

pub(super) fn open_session(
    shared: &Arc<Shared>,
    stream: &mut TcpStream,
    request: &Request,
    server: &str,
    connector: &Arc<dyn StdioConnector>,
) -> Result<(), Refusal> {
    let started = Instant::now();
    let _span = crate::phase_telemetry::span("mcp_front_door_session_open");
    if lock(&shared.sessions).len() >= MAX_SESSIONS {
        return Err(refusal(503, "too_many_sessions", "too many open sessions"));
    }
    let (channel, reply) = connector.connect(&request.body).map_err(|reason| {
        shared.event(
            server,
            "session_refused",
            Some(&reason),
            BTreeMap::new(),
            true,
        );
        refusal(
            503,
            "upstream_unavailable",
            format!("the server cannot be shared now: {reason}"),
        )
    })?;
    let id = new_session_id().map_err(|_| refusal(500, "no_randomness", "no session id"))?;
    let session = Arc::new(StdioSession {
        server: server.to_string(),
        writer: Mutex::new(channel.writer),
        waiters: Mutex::new(HashMap::new()),
        last_used: Mutex::new(Instant::now()),
        closed: AtomicBool::new(false),
    });
    let reader_session = Arc::clone(&session);
    let reader_shared = Arc::clone(shared);
    let reader_server = server.to_string();
    let mut reader = channel.reader;
    thread::Builder::new()
        .name("mcp-front-door-session".into())
        .spawn(move || read_upstream(&reader_shared, &reader_server, &reader_session, &mut reader))
        .map_err(|_| refusal(500, "no_thread", "could not start a session reader"))?;
    lock(&shared.sessions).insert(id.clone(), session);
    shared
        .counters
        .sessions_opened
        .fetch_add(1, Ordering::Relaxed);
    shared.event(
        server,
        "session_opened",
        None,
        BTreeMap::from([("session_open".to_string(), elapsed_ms(started))]),
        false,
    );
    if respond_json(
        stream,
        200,
        &[("Mcp-Session-Id".to_string(), id.clone())],
        &reply,
    )
    .is_err()
    {
        shared.drop_session(&id);
    }
    Ok(())
}

/// Route every reply line from the upstream to the request waiting for it.
/// Server-initiated messages are dropped: no stream is offered for them.
/// A line that is not JSON, and a response nobody waits for (a server
/// answering a notification, for one), are counted and dropped.
pub(super) fn read_upstream(
    shared: &Arc<Shared>,
    server: &str,
    session: &Arc<StdioSession>,
    reader: &mut Box<dyn BufRead + Send>,
) {
    while let Ok(Some(line)) = read_message(reader) {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            shared
                .counters
                .mcp_upstream_non_json_line
                .fetch_add(1, Ordering::Relaxed);
            shared.event(
                server,
                "upstream_non_json_line",
                // A fixed reason, never the text (it may hold tokens), so the
                // throttle key does not depend on what the server prints.
                Some("non_json_line"),
                BTreeMap::new(),
                true,
            );
            continue;
        };
        if jsonrpc::kind(&message) != Kind::Response {
            continue;
        }
        let key = message.get("id").map(Value::to_string).unwrap_or_default();
        let sender = lock(&session.waiters).remove(&key);
        match sender {
            // A request that gave up waiting has dropped its receiver.
            Some(sender) => drop(sender.send(line)),
            None => {
                shared
                    .counters
                    .mcp_upstream_unmatched_response
                    .fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    session.close();
}
