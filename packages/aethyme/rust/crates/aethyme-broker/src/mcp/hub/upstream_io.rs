use super::*;

/// A line on an upstream's stdout that is not JSON: ignored, counted, and
/// logged at most once per [`NOISE_LOG_INTERVAL`].
pub(super) fn upstream_noise(hub: &Arc<Hub>, upstream: &Arc<Upstream>, line: &[u8]) {
    hub.count(&upstream.key, |counters| {
        counters.mcp_upstream_non_json_line += 1;
    });
    let due = {
        let mut state = lock(&upstream.state);
        let due = state
            .last_noise_log
            .is_none_or(|at| at.elapsed() >= NOISE_LOG_INTERVAL);
        if due {
            state.last_noise_log = Some(Instant::now());
        }
        due
    };
    if due {
        hub.audit(
            upstream,
            "upstream_non_json_line",
            // Never the text: it may hold tokens. Length only.
            Some(&format!("non_json_line bytes={}", line.len())),
        );
    }
}

pub(super) fn streams_of(state: &UpstreamState, clients: &[ClientId]) -> Vec<UnixStream> {
    clients
        .iter()
        .filter_map(|client| state.clients.get(client))
        .filter_map(|handle| handle.stream.try_clone().ok())
        .collect()
}

/// A client that cannot keep up is disconnected; the upstream never waits.
pub(super) fn close_overflowed(hub: &Arc<Hub>, upstream: &Arc<Upstream>, streams: Vec<UnixStream>) {
    for stream in streams {
        hub.count(&upstream.key, |counters| counters.queue_overflows += 1);
        hub.audit(upstream, "client_overflow", Some("client_queue"));
        let _closed = stream.shutdown(std::net::Shutdown::Both);
    }
}
