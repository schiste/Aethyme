use super::*;

/// Read the client's messages until it leaves (or overflows).
pub(super) fn serve_client(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    client: ClientId,
    reader: &mut BufReader<UnixStream>,
) {
    loop {
        let Ok(Some(line)) = read_message(reader) else {
            return;
        };
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            hub.count(&upstream.key, |counters| counters.errors += 1);
            continue;
        };
        let mut counted_request = false;
        let mut counted_cancel = false;
        let outcome = {
            let mut state = lock(&upstream.state);
            if message.is_array() {
                // JSON-RPC batches were removed from MCP: refuse, never drop.
                let error = jsonrpc::error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "batches are not supported",
                    None,
                );
                if reply_to(&state, client, &error) {
                    Dispatch::Handled
                } else {
                    Dispatch::Overflow("client_queue")
                }
            } else {
                match jsonrpc::kind(&message) {
                    Kind::Request => {
                        counted_request = true;
                        dispatch_request(&hub.config, &mut state, client, message)
                    }
                    Kind::Notification => {
                        counted_cancel = message.get("method").and_then(Value::as_str)
                            == Some("notifications/cancelled");
                        match state.router.client_notification(client, message) {
                            Some(notification) => {
                                let sent = state.writer.as_ref().is_none_or(|writer| {
                                    writer.offer(jsonrpc::encode(&notification))
                                });
                                if sent {
                                    Dispatch::Handled
                                } else {
                                    Dispatch::Overflow("upstream_queue")
                                }
                            }
                            None => {
                                counted_cancel = false;
                                Dispatch::Handled
                            }
                        }
                    }
                    // Clients answer no server requests: none are routed.
                    Kind::Response | Kind::Invalid => Dispatch::Handled,
                }
            }
        };
        if counted_request || counted_cancel {
            hub.count(&upstream.key, |counters| {
                if counted_request {
                    counters.requests += 1;
                }
                if counted_cancel {
                    counters.cancellations += 1;
                }
            });
        }
        if let Dispatch::Overflow(reason) = outcome {
            hub.count(&upstream.key, |counters| counters.queue_overflows += 1);
            hub.audit(upstream, "client_overflow", Some(reason));
            return;
        }
    }
}

pub(super) fn client_gone(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    client: ClientId,
    stream: &UnixStream,
) {
    let _closed = stream.shutdown(std::net::Shutdown::Both);
    let became_idle = {
        let mut state = lock(&upstream.state);
        state.clients.remove(&client);
        state.held.retain(|(owner, _)| *owner != client);
        for message in state.router.client_gone(client) {
            if let Some(writer) = &state.writer {
                // A full queue only loses a cancellation; the reply is dropped anyway.
                let _queued = writer.offer(jsonrpc::encode(&message));
            }
        }
        if state.clients.is_empty() && !state.phase.stopped() {
            state.idle_since = Some(Instant::now());
            true
        } else {
            false
        }
    };
    hub.count(&upstream.key, |counters| counters.clients_disconnected += 1);
    if became_idle {
        hub.wake.notify_all();
    }
}
