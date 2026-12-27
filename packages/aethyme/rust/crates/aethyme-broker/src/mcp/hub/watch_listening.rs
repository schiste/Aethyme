use super::*;

/// Mark an HTTP upstream ready once its port accepts connections. One that
/// does not listen within the initialize deadline is killed, which counts
/// as a crash.
pub(super) fn watch_listening(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    generation: u64,
    port: u16,
) {
    let started = Instant::now();
    let deadline = started + hub.config.init_timeout;
    let mut retries = 0;
    loop {
        // The upstream leads its own group (process_group(0) at spawn).
        let (group, has_token) = {
            let state = lock(&upstream.state);
            (state.pid, state.token.is_some())
        };
        let verdict = group.map_or(Listeners::None, |group| listen::check(port, group));
        // The two listener snapshots raced (a listener bound between them):
        // look again shortly, a bounded number of times, as the private path
        // does (`http::wait_owned`).
        if verdict.transient() && retries < http::TRANSIENT_RETRIES && Instant::now() < deadline {
            retries += 1;
            crate::phase_telemetry::add("mcp_http_listen_transient_retry", Duration::ZERO);
            thread::sleep(LISTEN_POLL);
            continue;
        }
        // A server that answers without its token would let any local
        // process in: probed once, before anyone is told the URL.
        let mut refusal = verdict.reason();
        // Unverifiable: nothing is proven wrong with the server, so no
        // unhealthy mark and no crash; a later attach tries again.
        let mut unproven = verdict.unproven();
        if verdict == Listeners::Ours
            && has_token
            && let Some(path) = &upstream.spec.http_path
        {
            let probe = http::probe_token(port, path);
            unproven = matches!(probe, http::Probe::Inconclusive(_));
            if let http::Probe::Inconclusive(detail) = &probe {
                eprintln!(
                    "aethyme mcp hub: {}: the token probe was inconclusive ({detail}); the \
                     server must answer a request without its token with 401 or 403",
                    upstream.spec.name
                );
            }
            refusal = probe.refusal();
        }
        let mut state = lock(&upstream.state);
        if state.generation != generation || state.phase.stopped() || state.reaped >= generation {
            return;
        }
        if let Some(reason) = refusal.clone()
            && unproven
        {
            state.init = Init::Failed(reason.clone());
            drop(state);
            eprintln!(
                "aethyme mcp hub: {}: the HTTP upstream cannot be verified, so it is not used \
                 ({reason})",
                upstream.spec.name
            );
            {
                let mut hub_state = lock(&hub.state);
                hub_state.http_unverifiable = Some(reason.clone());
                // Forgotten, so the next attach starts afresh.
                if hub_state
                    .upstreams
                    .get(&upstream.key)
                    .is_some_and(|known| Arc::ptr_eq(known, upstream))
                {
                    hub_state.upstreams.remove(&upstream.key);
                }
            }
            hub.audit(upstream, "listener_unverified", Some(&reason));
            stop_upstream(hub, upstream, &reason);
            upstream.ready.notify_all();
            return;
        }
        if let Some(reason) = refusal {
            // Listening off loopback, someone else on the port, no way to
            // tell, or the token ignored: never used, and not restarted into
            // the same verdict.
            state.init = Init::Failed(reason.clone());
            drop(state);
            eprintln!(
                "aethyme mcp hub: {}: the HTTP upstream is not used ({reason})",
                upstream.spec.name
            );
            // Persisted before waiting clients learn of it.
            hub.mark_unhealthy(upstream, &reason);
            upstream.ready.notify_all();
            hub.audit(upstream, "listener_refused", Some(&reason));
            stop_upstream(hub, upstream, &reason);
            return;
        }
        if verdict == Listeners::Ours {
            state.init = Init::Ready(json!({"port": port}));
            drop(state);
            lock(&hub.state).http_unverifiable = None;
            upstream.ready.notify_all();
            hub.count(&upstream.key, |counters| {
                counters.last_listen_ms =
                    Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            });
            return;
        }
        if Instant::now() >= deadline {
            state.init = Init::Failed("listen_timeout".into());
            // Unreaped: checked above, under this lock.
            if let Some(pid) = state.pid {
                send_signal(pid, libc::SIGKILL);
            }
            drop(state);
            upstream.ready.notify_all();
            hub.audit(upstream, "listen_timeout", None);
            return;
        }
        drop(state);
        thread::sleep(LISTEN_POLL);
    }
}

/// A restarted upstream did not initialize (timeout or error reply): its
/// held requests fail retryably and the process is killed, which counts as
/// a crash toward the unhealthy rule (see [`upstream_exited`]).
pub(super) fn restart_initialize_failed(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    generation: u64,
    reason: &str,
) {
    {
        let mut state = lock(&upstream.state);
        if state.generation != generation
            || state.phase.stopped()
            || !matches!(state.init, Init::Pending)
            || !state.announce_on_ready
        {
            return;
        }
        state.init = Init::NotStarted;
        state.announce_on_ready = false;
        let held = std::mem::take(&mut state.held);
        for (client, request) in held {
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let error = jsonrpc::retryable_error(id, "the upstream server is restarting; retry");
            let _queued = reply_to(&state, client, &error);
        }
        // Signalled under the lock, and only while this generation is
        // unreaped: afterwards its group id may belong to another process.
        if state.reaped < generation
            && let Some(pid) = state.pid
        {
            send_signal(pid, libc::SIGKILL);
        }
    };
    upstream.ready.notify_all();
    hub.audit(upstream, "reinitialize_failed", Some(reason));
}
