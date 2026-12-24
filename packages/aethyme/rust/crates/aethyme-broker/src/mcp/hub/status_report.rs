use super::*;

/// What `aethyme mcp status` shows: the hub, its upstreams and counters.
/// Memory is sampled outside the hub lock, at most once a minute per key.
pub(super) fn status(hub: &Arc<Hub>) -> Value {
    let now = Instant::now();
    let to_sample: Vec<(String, u32)> = {
        let state = lock(&hub.state);
        state
            .upstreams
            .iter()
            .filter_map(|(key, upstream)| {
                let pid = lock(&upstream.state).pid?;
                let due = state.counters.get(key).is_none_or(|counters| {
                    counters
                        .memory_sampled
                        .is_none_or(|at| now.duration_since(at) >= MEMORY_SAMPLE_EVERY)
                });
                due.then(|| (key.clone(), pid))
            })
            .collect()
    };
    let samples: Vec<(String, Option<u64>)> = to_sample
        .into_iter()
        .map(|(key, pid)| (key, resident_kib(pid)))
        .collect();
    let mut state = lock(&hub.state);
    for (key, kib) in samples {
        let counters = state.counters.entry(key).or_default();
        counters.memory_sampled = Some(now);
        counters.memory_kib = kib;
    }
    let mut upstreams = Vec::new();
    for upstream in state.upstreams.values() {
        let upstream_state = lock(&upstream.state);
        let init = match &upstream_state.init {
            Init::NotStarted => "not_started",
            Init::Pending => "initializing",
            Init::Ready(_) => "ready",
            Init::Failed(_) => "failed",
        };
        upstreams.push(json!({
            "key_short": upstream.key_short,
            "name": upstream.spec.name,
            "pid": upstream_state.pid,
            "clients": upstream_state.clients.len(),
            "in_flight": upstream_state.router.in_flight(),
            "held": upstream_state.held.len(),
            "init": init,
            "protocol": upstream_state.protocol,
            "port": upstream_state.port,
            "idle_for_ms": upstream_state
                .idle_since
                .map(|since| u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)),
        }));
    }
    let unhealthy: BTreeMap<String, Value> = state
        .unhealthy
        .iter()
        .map(|(key, (until, reason))| {
            (
                key[..12.min(key.len())].to_string(),
                json!({"seconds_left": until.saturating_duration_since(now).as_secs(), "reason": reason}),
            )
        })
        .collect();
    let counters: BTreeMap<String, &KeyCounters> = state
        .counters
        .iter()
        .map(|(key, counters)| (key[..12.min(key.len())].to_string(), counters))
        .collect();
    json!({
        "hub": 1,
        "pid": std::process::id(),
        "build": build_identity(),
        "connections": hub.connections.load(Ordering::Acquire),
        "open_files": super::super::open_files::usage(),
        "upstreams": upstreams,
        "http_unverifiable": state.http_unverifiable,
        "trusted_attach": hub.config.trusted.is_some(),
        "refusals": state.refusals,
        "unhealthy": unhealthy,
        "counters": counters,
    })
}

/// Resident set size in KiB, from `ps`.
pub(super) fn resident_kib(pid: u32) -> Option<u64> {
    ps_column("rss", pid)?.parse().ok()
}
