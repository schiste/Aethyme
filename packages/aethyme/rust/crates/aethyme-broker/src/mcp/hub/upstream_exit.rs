use super::*;

/// The upstream's output ended. Expected after a stop; otherwise a crash:
/// fail in-flight requests, then restart with backoff or mark unhealthy.
pub(super) fn upstream_exited(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    generation: u64,
    status: Option<std::process::ExitStatus>,
) {
    let (failed, uptime, lease, lost, http_ended) = {
        let mut state = lock(&upstream.state);
        state.reaped = state.reaped.max(generation);
        if state.generation != generation {
            return;
        }
        // Duplicate or out-of-order exits cannot consume a new lease.
        let uptime = match state.phase {
            ProcessPhase::Running(at) => {
                if state.phase.apply(ProcessEvent::Exited).is_err() {
                    return;
                }
                Some(at.elapsed())
            }
            ProcessPhase::Stopped => None,
            ProcessPhase::Backoff | ProcessPhase::Starting => return,
        };
        let lease = state.lease.take();
        if let Some(record) = state.record.take() {
            let _removed = fs::remove_file(record);
        }
        if state.phase.stopped() {
            drop(state);
            release_lease(lease);
            return;
        }
        state.writer = None;
        state.pid = None;
        if matches!(state.init, Init::Pending | Init::Ready(_)) {
            state.init = Init::NotStarted;
            upstream.ready.notify_all();
        }
        let failed = state
            .router
            .fail_all("the upstream server exited; retry the request");
        // A client that cannot even receive its error is disconnected, and
        // so is every HTTP client: its session died with the server.
        let mut lost: Vec<ClientId> = state
            .clients
            .iter()
            .filter(|(_, handle)| handle.is_http())
            .map(|(client, _)| *client)
            .collect();
        state.token = None;
        let http_ended = lost.len();
        for (client, error) in &failed {
            if let Some(handle) = state.clients.get(client)
                && !handle.offer(jsonrpc::encode(error))
            {
                lost.push(*client);
            }
        }
        let lost = streams_of(&state, &lost);
        (failed.len(), uptime, lease, lost, http_ended)
    };
    release_lease(lease);
    for stream in lost {
        let _closed = stream.shutdown(std::net::Shutdown::Both);
    }
    let reason = status.map(|status| status.to_string());
    hub.audit(upstream, "upstream_crashed", reason.as_deref());
    let now = Instant::now();
    let unhealthy = {
        let mut state = lock(&hub.state);
        let crashes = state.crashes.entry(upstream.key.clone()).or_default();
        crashes.push_back(now);
        while crashes
            .front()
            .is_some_and(|at| now.duration_since(*at) > CRASH_WINDOW)
        {
            crashes.pop_front();
        }
        let unhealthy = crashes.len() >= CRASHES_UNHEALTHY;
        let counters = state.counters.entry(upstream.key.clone()).or_default();
        counters.crashes += 1;
        counters.errors += failed as u64;
        counters.http_sessions_ended += http_ended as u64;
        unhealthy
    };
    if unhealthy {
        hub.mark_unhealthy(upstream, "crashes");
        hub.audit(upstream, "unhealthy", Some("crashes"));
        stop_upstream(hub, upstream, "unhealthy");
        return;
    }
    let backoff = {
        let mut state = lock(&upstream.state);
        // A run that lasted a minute resets the backoff.
        if uptime.is_some_and(|uptime| uptime >= Duration::from_secs(60)) {
            state.backoff = hub.config.initial_backoff;
        }
        let backoff = state.backoff;
        state.backoff = (state.backoff * 2).min(hub.config.max_backoff);
        backoff
    };
    let restart_hub = Arc::clone(hub);
    let restart_upstream = Arc::clone(upstream);
    let spawned = thread::Builder::new()
        .name("mcp-hub-restart".into())
        .spawn(move || {
            thread::sleep(backoff);
            if lock(&restart_upstream.state).phase.stopped() {
                return;
            }
            restart_hub.count(&restart_upstream.key, |counters| counters.restarts += 1);
            if let Err(reason) = start_with_retry(&restart_hub, &restart_upstream, None) {
                eprintln!(
                    "aethyme mcp hub: {}: restart failed: {reason}",
                    restart_upstream.spec.name
                );
                restart_hub.mark_unhealthy(&restart_upstream, &reason);
                stop_upstream(&restart_hub, &restart_upstream, "restart_failed");
            }
        });
    if let Err(error) = spawned {
        eprintln!("aethyme mcp hub: scheduling restart failed: {error}");
        hub.mark_unhealthy(upstream, "restart_thread_failed");
        stop_upstream(hub, upstream, "restart_thread_failed");
    }
}
