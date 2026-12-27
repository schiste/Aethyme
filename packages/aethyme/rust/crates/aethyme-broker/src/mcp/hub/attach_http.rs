use super::*;

/// Accept an HTTP client: once the upstream listens, send it the URL (one
/// `{"aethyme_hub": "ready", "url"}` line) and register it, so the upstream
/// stays up while it is connected. `None` after a fallback line.
pub(super) fn attach_http_client(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    stream: &mut UnixStream,
) -> Option<ClientId> {
    stream.write_all(&hello_reply(true, None)).ok()?;
    let path = upstream.spec.http_path.clone()?;
    let deadline = Instant::now() + hub.config.init_timeout;
    let id = hub.next_client.fetch_add(1, Ordering::Relaxed);
    let registered: Result<(u16, Option<String>), String> = {
        let mut state = lock(&upstream.state);
        let outcome = loop {
            // A failure's own reason wins over the stop that follows it.
            if let Init::Failed(reason) = &state.init {
                break Err(reason.clone());
            }
            if state.phase.stopped() {
                break Err("upstream_stopped".to_string());
            }
            if matches!(state.init, Init::Ready(_)) {
                break state
                    .port
                    .map(|port| (port, state.token.clone()))
                    .ok_or_else(|| "upstream_without_port".into());
            }
            let now = Instant::now();
            if now >= deadline {
                break Err("listen_timeout".to_string());
            }
            state = upstream
                .ready
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        if outcome.is_ok() {
            state.clients.insert(
                id,
                ClientHandle {
                    kind: ClientKind::Http,
                    stream: stream.try_clone().ok()?,
                },
            );
            state.idle_since = None;
        }
        outcome
    };
    let control = match &registered {
        Ok((port, token)) => {
            json!({"aethyme_hub": "ready", "url": http::url(*port, &path), "token": token})
        }
        Err(reason) => {
            hub.fallback(&upstream.key, &upstream.spec.name, reason);
            json!({"aethyme_hub": "fallback", "reason": reason})
        }
    };
    let sent = stream.write_all(&jsonrpc::encode(&control));
    registered.ok()?;
    hub.count(&upstream.key, |counters| {
        counters.name = upstream.spec.name.clone();
        counters.clients_connected += 1;
    });
    if sent.is_err() {
        // client_gone runs once the caller sees the closed connection.
        crate::warn_unrecorded("send an MCP hub ready line", sent);
    }
    Some(id)
}
