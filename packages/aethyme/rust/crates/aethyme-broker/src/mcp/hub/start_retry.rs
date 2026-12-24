use super::*;

/// A failure a second try can cure: the OS refused a spawn for the moment
/// (process or memory pressure), or the host lease registry was busy.
pub(super) fn transient_start_failure(reason: &str) -> bool {
    reason.starts_with("upstream_spawn_failed") || reason == "lease_unavailable"
}

/// The sleeps between start attempts: the backoff doubles from `initial` up
/// to `max`, at most `MAX_START_ATTEMPTS - 1` of them, and with a `budget`
/// the schedule ends before the cumulative sleep would pass it.
pub(in super::super) fn start_retry_sleeps(
    initial: Duration,
    max: Duration,
    budget: Option<Duration>,
) -> Vec<Duration> {
    let mut sleeps = Vec::new();
    let mut total = Duration::ZERO;
    let mut backoff = initial;
    while sleeps.len() + 1 < MAX_START_ATTEMPTS as usize {
        if budget.is_some_and(|budget| total + backoff > budget) {
            break;
        }
        sleeps.push(backoff);
        total += backoff;
        backoff = (backoff * 2).min(max);
    }
    sleeps
}

/// [`start_process`], repeated after a transient failure so one bad moment
/// never marks a server unhealthy (that mark lasts ten minutes and outlives
/// the hub). The backoff starts at the configured initial backoff and doubles.
pub(super) fn start_with_retry(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    budget: Option<Duration>,
) -> Result<(), String> {
    let sleeps = start_retry_sleeps(hub.config.initial_backoff, hub.config.max_backoff, budget);
    let mut retries = sleeps.into_iter();
    loop {
        let _span = crate::phase_telemetry::span("mcp_hub_start_attempt");
        match start_process(hub, upstream) {
            Err(reason)
                if transient_start_failure(&reason) && !lock(&upstream.state).phase.stopped() =>
            {
                drop(_span);
                let Some(sleep) = retries.next() else {
                    return Err(reason);
                };
                hub.count(&upstream.key, |counters| {
                    counters.name = upstream.spec.name.clone();
                    counters.start_retries += 1;
                });
                hub.audit(upstream, "upstream_start_retry", Some(&reason));
                thread::sleep(sleep);
            }
            other => return other,
        }
    }
}

/// The host-lease request id of one start attempt. The pid is part of it:
/// a start that failed after the generation was chosen is retried with the
/// same generation, and a registry that remembers the earlier request must
/// not see the same id with different contents.
pub(in super::super) fn lease_request_name(
    hub_pid: u32,
    key_short: &str,
    generation: u64,
    pid: u32,
) -> String {
    format!("mcp-upstream-{hub_pid}-{key_short}-{generation}-{pid}")
}
