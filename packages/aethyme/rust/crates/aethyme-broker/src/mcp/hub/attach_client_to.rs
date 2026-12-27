use super::*;

pub(super) fn attach_client_to(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    stream: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
    sibling: &mut Option<Arc<Upstream>>,
) -> Option<(ClientId, Arc<Upstream>)> {
    stream.write_all(&hello_reply(true, None)).ok()?;
    stream.set_read_timeout(Some(FIRST_MESSAGE_TIMEOUT)).ok()?;
    let line = read_message(reader).ok()??;
    let initialize: Value = serde_json::from_slice(&line).ok()?;
    if initialize.get("method").and_then(Value::as_str) != Some("initialize") {
        return None;
    }
    let client_id = initialize.get("id").cloned().unwrap_or(Value::Null);
    let requested = initialize
        .pointer("/params/protocolVersion")
        .and_then(Value::as_str)
        .map(str::to_string);
    let fallback = |stream: &mut UnixStream, reason: &str| {
        hub.fallback(&upstream.key, &upstream.spec.name, reason);
        crate::warn_unrecorded(
            "send an MCP hub fallback",
            stream.write_all(&jsonrpc::encode(
                &json!({"aethyme_hub": "fallback", "reason": reason}),
            )),
        );
    };
    if requested
        .as_deref()
        .is_some_and(|version| !valid_protocol(version))
    {
        // Never a key, an event or a process for a value no client sends.
        fallback(stream, "protocol_version");
        return None;
    }
    let mut upstream = Arc::clone(upstream);
    let mut split = false;
    let result = loop {
        let result = match initialized_result(hub, &upstream, requested.as_deref()) {
            Ok(result) => result,
            Err(reason) => {
                fallback(stream, &reason);
                return None;
            }
        };
        if split || lock(&upstream.state).protocol == requested {
            break result;
        }
        // Another client's version: it gets an upstream of its own instead of
        // being refused (and, behind the front door, answered with a 503).
        match protocol_upstream(hub, &upstream, requested.as_deref()) {
            Ok(found) => {
                *sibling = Some(Arc::clone(&found));
                upstream = found;
                split = true;
            }
            Err(reason) => {
                fallback(stream, &reason);
                return None;
            }
        }
    };
    let upstream = &upstream;
    stream.set_read_timeout(None).ok()?;
    let (outbox, receiver) = Outbox::new(hub.config.client_queue, hub.config.client_queue_bytes);
    let id = hub.next_client.fetch_add(1, Ordering::Relaxed);
    {
        let mut state = lock(&upstream.state);
        if state.protocol != requested {
            drop(state);
            fallback(stream, "protocol_version");
            return None;
        }
        if state.phase.stopped() {
            drop(state);
            fallback(stream, "upstream_stopped");
            return None;
        }
        state.clients.insert(
            id,
            ClientHandle {
                kind: ClientKind::Stdio(outbox.clone()),
                stream: stream.try_clone().ok()?,
            },
        );
        state.idle_since = None;
    }
    hub.count(&upstream.key, |counters| {
        counters.name = upstream.spec.name.clone();
        counters.clients_connected += 1;
    });
    let mut writer = stream.try_clone().ok()?;
    let written = Arc::clone(&outbox.bytes);
    let spawned = thread::Builder::new()
        .name("mcp-hub-client-writer".into())
        .spawn(move || {
            for bytes in receiver {
                let length = bytes.len();
                let failed = writer.write_all(&bytes).is_err();
                Outbox::written(&written, length);
                if failed {
                    break;
                }
            }
            // Already closed by client_gone or an overflow is fine.
            let _closed = writer.shutdown(std::net::Shutdown::Both);
        });
    if spawned.is_err() {
        return None;
    }
    // The client's initialize is answered from the cached result.
    outbox
        .offer(jsonrpc::encode(
            &json!({"jsonrpc": "2.0", "id": client_id, "result": result}),
        ))
        .then_some((id, Arc::clone(upstream)))
}
