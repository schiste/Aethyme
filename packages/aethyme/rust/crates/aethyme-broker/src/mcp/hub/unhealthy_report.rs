use super::*;

/// Why `key` is unhealthy in the hub directory, if it still is.
pub fn unhealthy_reason(directory: &Path, key: &str) -> Option<String> {
    let now = telemetry::now_ms();
    read_unhealthy(directory)
        .remove(key)
        .filter(|mark| unhealthy_left(mark.until_ms, now).is_some())
        .map(|mark| mark.reason)
}

impl Hub {
    /// Mark `key` unhealthy and forget its upstream (if it is this one).
    pub(super) fn mark_unhealthy(&self, upstream: &Arc<Upstream>, reason: &str) {
        let pause = unhealthy_for(reason);
        let now = Instant::now();
        let mut state = lock(&self.state);
        state
            .unhealthy
            .insert(upstream.key.clone(), (now + pause, reason.to_string()));
        state.crashes.remove(&upstream.key);
        if state
            .upstreams
            .get(&upstream.key)
            .is_some_and(|current| Arc::ptr_eq(current, upstream))
        {
            state.upstreams.remove(&upstream.key);
        }
        state.last_activity = now;
        drop(state);
        self.wake.notify_all();
        let until_ms = telemetry::now_ms() + u64::try_from(pause.as_millis()).unwrap_or(0);
        crate::warn_unrecorded(
            "persist an unhealthy MCP key",
            persist_unhealthy(
                &self.config.paths.directory,
                &upstream.key,
                until_ms,
                reason,
            ),
        );
    }
}
