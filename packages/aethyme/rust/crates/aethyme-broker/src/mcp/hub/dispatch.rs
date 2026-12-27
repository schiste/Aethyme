use super::*;

/// Answer a client directly; an overflow when its queue is full.
pub(super) fn answer(state: &UpstreamState, client: ClientId, reply: Value) -> Dispatch {
    if reply_to(state, client, &reply) {
        Dispatch::Handled
    } else {
        Dispatch::Overflow("client_queue")
    }
}

pub(super) fn ready_for_requests(state: &UpstreamState) -> bool {
    state.writer.is_some() && matches!(state.init, Init::Ready(_))
}

/// Handle one client request under the upstream lock.
pub(super) fn dispatch_request(
    config: &HubConfig,
    state: &mut UpstreamState,
    client: ClientId,
    message: Value,
) -> Dispatch {
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    match message.get("method").and_then(Value::as_str) {
        Some("initialize") => {
            let result = match &state.init {
                Init::Ready(result) => result.clone(),
                _ => json!({}),
            };
            return answer(
                state,
                client,
                json!({"jsonrpc": "2.0", "id": id, "result": result}),
            );
        }
        Some("ping") => {
            return answer(
                state,
                client,
                json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            );
        }
        _ => {}
    }
    if !ready_for_requests(state) {
        // Restarting: hold the request until the upstream is initialized.
        if !state.phase.stopped() && state.held.len() < HELD_LIMIT {
            state.held.push((client, message));
            return Dispatch::Handled;
        }
        return answer(
            state,
            client,
            jsonrpc::retryable_error(id, "the upstream server is restarting; retry"),
        );
    }
    if state.router.client_in_flight(client) >= config.per_client_in_flight
        || state.router.in_flight() >= config.global_in_flight
    {
        return answer(
            state,
            client,
            jsonrpc::retryable_error(id, "too many requests in flight; retry"),
        );
    }
    match state.router.client_request(client, message) {
        Action::Reply(reply) => answer(state, client, reply),
        Action::Upstream(forwarded) => {
            let sent = state
                .writer
                .as_ref()
                .is_some_and(|writer| writer.offer(jsonrpc::encode(&forwarded)));
            if sent {
                Dispatch::Handled
            } else {
                Dispatch::Overflow("upstream_queue")
            }
        }
    }
}
