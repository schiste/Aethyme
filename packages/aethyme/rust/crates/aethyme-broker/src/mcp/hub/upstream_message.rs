use super::*;

/// Route one upstream message (the hub's own initialize reply included).
pub(super) fn upstream_message(hub: &Arc<Hub>, upstream: &Arc<Upstream>, message: Value) {
    let mut state = lock(&upstream.state);
    // Only while the hub's own initialize is outstanding: a later id 0 (a
    // server answering `notifications/initialized` with an error) is an
    // unmatched response, never a failed initialize.
    if jsonrpc::kind(&message) == Kind::Response
        && message.get("id").and_then(Value::as_u64) == Some(HUB_INITIALIZE_ID)
        && matches!(state.init, Init::Pending)
    {
        if message.get("error").is_some() && state.announce_on_ready {
            // A restart that cannot initialize: handled like a crash.
            let generation = state.generation;
            drop(state);
            restart_initialize_failed(hub, upstream, generation, "initialize_error");
            return;
        }
        let announce = std::mem::take(&mut state.announce_on_ready);
        if let Some(error) = message.get("error") {
            state.init = Init::Failed(format!(
                "upstream_initialize_error:{}",
                error.get("code").and_then(Value::as_i64).unwrap_or(0)
            ));
            upstream.ready.notify_all();
            return;
        }
        let result = message.get("result").cloned().unwrap_or(json!({}));
        state.negotiated = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .map(str::to_string);
        state.initialized_once = true;
        state.init = Init::Ready(result);
        if let Some(writer) = &state.writer {
            let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
            let _queued = writer.offer(jsonrpc::encode(&initialized));
        }
        if announce {
            // The new process has no subscriptions yet.
            let renewals = state.router.resubscribe();
            if let Some(writer) = &state.writer {
                for renewal in renewals {
                    let _queued = writer.offer(jsonrpc::encode(&renewal));
                }
            }
        }
        let mut overflowed = Vec::new();
        if announce {
            let changed = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
            for (client, handle) in &state.clients {
                if !handle.offer(jsonrpc::encode(&changed)) {
                    overflowed.push(*client);
                }
            }
        }
        // Requests held during the restart go out now, in arrival order.
        let held = std::mem::take(&mut state.held);
        for (client, request) in held {
            if !state.clients.contains_key(&client) {
                continue;
            }
            if let Dispatch::Overflow(_) =
                dispatch_request(&hub.config, &mut state, client, request)
            {
                overflowed.push(client);
            }
        }
        let streams = streams_of(&state, &overflowed);
        upstream.ready.notify_all();
        drop(state);
        close_overflowed(hub, upstream, streams);
        return;
    }
    let is_error = message.get("error").is_some();
    let before = state.router.dropped;
    let mut overflowed = Vec::new();
    for route in state.router.upstream_message(message) {
        match route {
            Route::Client(client, message) => {
                if let Some(handle) = state.clients.get(&client)
                    && !handle.offer(jsonrpc::encode(&message))
                {
                    overflowed.push(client);
                }
            }
            Route::Broadcast(message) => {
                let bytes = jsonrpc::encode(&message);
                for (client, handle) in &state.clients {
                    if !handle.offer(bytes.clone()) {
                        overflowed.push(*client);
                    }
                }
            }
            Route::Upstream(message) => {
                if let Some(writer) = &state.writer {
                    let _queued = writer.offer(jsonrpc::encode(&message));
                }
            }
        }
    }
    let after = state.router.dropped;
    let streams = streams_of(&state, &overflowed);
    drop(state);
    let refused = after.server_requests - before.server_requests;
    let dropped_logs = after.log_messages - before.log_messages;
    let dropped_notifications = after.notifications - before.notifications;
    let failed_resubscribes = after.failed_resubscribes - before.failed_resubscribes;
    let unmatched = after.unmatched_responses - before.unmatched_responses;
    if unmatched > 0 {
        hub.count(&upstream.key, |counters| {
            counters.mcp_upstream_unmatched_response += unmatched;
        });
    }
    let is_error = is_error && unmatched == 0;
    if is_error
        || refused > 0
        || dropped_logs > 0
        || dropped_notifications > 0
        || failed_resubscribes > 0
    {
        hub.count(&upstream.key, |counters| {
            counters.errors += u64::from(is_error);
            counters.refused_server_requests += refused;
            counters.dropped_log_messages += dropped_logs;
            counters.dropped_notifications += dropped_notifications;
            counters.failed_resubscribes += failed_resubscribes;
        });
    }
    close_overflowed(hub, upstream, streams);
}
