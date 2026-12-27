use super::*;

/// Stop an upstream for good: held requests fail, clients are disconnected,
/// its input closes, its process group gets SIGTERM and, after a grace
/// period, SIGKILL.
pub(super) fn stop_upstream(hub: &Arc<Hub>, upstream: &Arc<Upstream>, reason: &str) {
    let (pid, streams, port_lease) = {
        let mut state = lock(&upstream.state);
        state.phase.stop();
        state.writer = None;
        let held = std::mem::take(&mut state.held);
        for (client, request) in held {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let error = jsonrpc::retryable_error(id, "the upstream server stopped; retry");
            let _queued = reply_to(&state, client, &error);
        }
        let streams: Vec<UnixStream> = state
            .clients
            .values()
            .filter_map(|handle| handle.stream.try_clone().ok())
            .collect();
        state.port = None;
        (
            state.pid.take().map(|pid| (pid, state.generation)),
            streams,
            state.port_lease.take(),
        )
    };
    release_lease(port_lease);
    remove_token_directory(hub, upstream);
    upstream.ready.notify_all();
    for stream in streams {
        let _closed = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Some((pid, generation)) = pid {
        send_signal(pid, libc::SIGTERM);
        let watched = Arc::clone(upstream);
        let spawned = thread::Builder::new()
            .name("mcp-hub-stop".into())
            .spawn(move || {
                thread::sleep(STOP_GRACE);
                // Once reaped, the group id may belong to another process.
                if lock(&watched.state).reaped < generation {
                    send_signal(pid, libc::SIGKILL);
                }
            });
        crate::warn_unrecorded("schedule an MCP upstream kill", spawned);
    }
    hub.audit(upstream, "upstream_stopped", Some(reason));
}
