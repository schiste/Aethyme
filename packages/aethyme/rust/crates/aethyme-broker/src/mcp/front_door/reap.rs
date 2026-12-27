use super::*;

pub(super) fn reap_loop(
    shared: &Arc<Shared>,
    stop: &std::sync::mpsc::Receiver<()>,
    address: SocketAddr,
) {
    loop {
        match stop.recv_timeout(shared.config.reap_every) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        reap(shared);
        if let Some(idle_exit) = shared.config.idle_exit {
            let idle = lock(&shared.last_request).elapsed() >= idle_exit
                && lock(&shared.sessions).is_empty()
                && lock(&shared.launches)
                    .values()
                    .all(|entry| entry.in_flight == 0);
            if idle {
                shared.request_stop(address);
                return;
            }
        }
    }
}

pub(super) fn reap(shared: &Arc<Shared>) {
    let expired: Vec<String> = lock(&shared.sessions)
        .iter()
        .filter(|(_, session)| {
            session.closed.load(Ordering::Acquire)
                || lock(&session.last_used).elapsed() >= shared.config.session_idle
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in expired {
        shared.drop_session(&id);
    }
    let idle: Vec<(String, Arc<dyn HttpUpstream>)> = lock(&shared.launches)
        .iter()
        .filter_map(|(name, entry)| match &entry.launch {
            Ok(Some(ServerLaunch::Http { upstream, .. }))
                if entry.in_flight == 0
                    && entry.last_used.elapsed() >= shared.config.upstream_idle
                    && upstream.running() =>
            {
                Some((name.clone(), Arc::clone(upstream)))
            }
            _ => None,
        })
        .collect();
    for (_, upstream) in idle {
        let started = Instant::now();
        upstream.stop();
        shared.event(
            "http",
            "upstream_stopped",
            Some("idle"),
            BTreeMap::from([("stop".to_string(), elapsed_ms(started))]),
            false,
        );
    }
}
