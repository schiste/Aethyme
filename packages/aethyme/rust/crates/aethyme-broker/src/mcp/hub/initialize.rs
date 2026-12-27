use super::*;

/// The params the hub initializes an upstream with: no client capabilities
/// and its own identity, whatever the first client declared.
pub(super) fn hub_initialize_params(protocol: Option<&str>) -> Value {
    json!({
        "protocolVersion": protocol.unwrap_or("2025-06-18"),
        "capabilities": {},
        "clientInfo": {"name": "aethyme-mcp-hub", "version": env!("CARGO_PKG_VERSION")},
    })
}

/// The upstream's cached initialize result, initializing it first (with
/// the hub's own params) if nobody has. An initialize that never answers
/// marks the key unhealthy and stops the upstream; waiters fail at once.
pub(super) fn initialized_result(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    requested: Option<&str>,
) -> Result<Value, String> {
    let deadline = Instant::now() + hub.config.init_timeout;
    let mut state = lock(&upstream.state);
    loop {
        // While the process starts, wait; the timeout below still applies.
        if state.phase != ProcessPhase::Starting && matches!(state.init, Init::NotStarted) {
            if state.writer.is_none() || state.phase.stopped() {
                return Err("upstream_restarting".into());
            }
            state.protocol = requested.map(str::to_string);
            send_initialize(&mut state)?;
        }
        match &state.init {
            Init::Ready(result) => return Ok(result.clone()),
            Init::Failed(reason) => return Err(reason.clone()),
            Init::NotStarted | Init::Pending => {}
        }
        let now = Instant::now();
        if now >= deadline {
            state.init = Init::Failed("initialize_timeout".into());
            upstream.ready.notify_all();
            drop(state);
            hub.mark_unhealthy(upstream, "initialize_timeout");
            stop_upstream(hub, upstream, "initialize_timeout");
            return Err("initialize_timeout".into());
        }
        state = upstream
            .ready
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

pub(super) fn send_initialize(state: &mut UpstreamState) -> Result<(), String> {
    let message = json!({
        "jsonrpc": "2.0",
        "id": HUB_INITIALIZE_ID,
        "method": "initialize",
        "params": hub_initialize_params(
            state.protocol.as_deref().or(state.negotiated.as_deref())
        ),
    });
    let writer = state
        .writer
        .as_ref()
        .ok_or_else(|| "upstream_restarting".to_string())?;
    if !writer.offer(jsonrpc::encode(&message)) {
        return Err("upstream_busy".into());
    }
    state.init = Init::Pending;
    Ok(())
}

/// Queue a reply the hub answers itself; false when the client is gone or
/// its queue is full.
pub(super) fn reply_to(state: &UpstreamState, client: ClientId, reply: &Value) -> bool {
    state
        .clients
        .get(&client)
        .is_some_and(|handle| handle.offer(jsonrpc::encode(reply)))
}
