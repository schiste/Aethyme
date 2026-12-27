use super::*;

/// Bridge `input` (the agent's stdin) to the server at `url` until input
/// ends, the server ends the session, or `options.stop` is set. Requests
/// run concurrently (at most 64); at the end of input the bridge waits
/// (bounded) for those in flight, then ends the session.
pub fn bridge(
    url: &str,
    mut input: impl BufRead + Send + 'static,
    output: Output,
    options: BridgeOptions,
) -> Ended {
    let Some(target) = parse_url(url) else {
        eprintln!("aethyme mcp: {url} is not a loopback HTTP URL");
        return Ended::InvalidUrl;
    };
    let shared = Arc::new(Shared {
        target,
        token: options.token,
        idle: options.idle_timeout,
        output,
        session: Mutex::new(Session {
            id: None,
            protocol: None,
        }),
        pending: Mutex::new(HashMap::new()),
        lost: Mutex::new(None),
        ended: AtomicBool::new(false),
    });
    // Input is read on its own thread, so a lost session ends the bridge
    // without waiting for the agent's next message.
    let (lines, incoming) = channel::<Vec<u8>>();
    let reader = thread::Builder::new()
        .name("mcp-http-stdin".into())
        .spawn(move || {
            while let Ok(Some(line)) = read_message(&mut input) {
                if lines.send(line).is_err() {
                    break;
                }
            }
        });
    if let Err(error) = reader {
        eprintln!("aethyme mcp: could not read input: {error}");
        return Ended::SessionLost("input_unreadable".into());
    }
    let mut in_flight: Vec<thread::JoinHandle<()>> = Vec::new();
    let mut listening = false;
    let stopped = |shared: &Shared| {
        options
            .stop
            .load(Ordering::Acquire)
            .then(|| "server_gone".to_string())
            .or_else(|| shared.lost())
    };
    loop {
        if let Some(reason) = stopped(&shared) {
            shared.finish("the MCP server ended this session; restart the server");
            return Ended::SessionLost(reason);
        }
        let line = match incoming.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let is_initialize = message.get("method").and_then(Value::as_str) == Some("initialize");
        if is_initialize || jsonrpc::kind(&message) != Kind::Request {
            // initialize first (it creates the session), and notifications
            // and responses in order.
            post(&shared, &message);
            let has_session = lock(&shared.session).id.is_some();
            if is_initialize && has_session && !listening {
                listening = true;
                let listener = Arc::clone(&shared);
                let spawned = thread::Builder::new()
                    .name("mcp-http-listen".into())
                    .spawn(move || listen_stream(&listener));
                crate::warn_unrecorded("listen for MCP server messages", spawned);
            }
            continue;
        }
        // At most MAX_IN_FLIGHT requests at once; the next one waits.
        loop {
            in_flight.retain(|handle| !handle.is_finished());
            if in_flight.len() < MAX_IN_FLIGHT || stopped(&shared).is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let worker = Arc::clone(&shared);
        match thread::Builder::new()
            .name("mcp-http-request".into())
            .spawn(move || post(&worker, &message))
        {
            Ok(handle) => in_flight.push(handle),
            Err(error) => eprintln!("aethyme mcp: could not send a request: {error}"),
        }
    }
    let deadline = Instant::now() + DRAIN_TIMEOUT;
    while in_flight.iter().any(|handle| !handle.is_finished())
        && Instant::now() < deadline
        && stopped(&shared).is_none()
    {
        thread::sleep(Duration::from_millis(20));
    }
    let lost = stopped(&shared);
    shared.finish("the bridge stopped before the MCP server answered; retry");
    if lost.is_none() && lock(&shared.session).id.is_some() {
        let headers = shared.headers("application/json");
        let _deleted = request(
            &shared.target,
            "DELETE",
            &headers,
            None,
            Some(Duration::from_secs(5)),
        );
    }
    match lost {
        Some(reason) => Ended::SessionLost(reason),
        None => Ended::Done,
    }
}
