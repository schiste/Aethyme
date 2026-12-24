use super::*;

/// Sleep until the next deadline: idle upstreams, unhealthy marks, and the
/// hub's own grace. No deadline, no wakeup. Upstreams are stopped outside
/// the hub lock.
pub(super) fn lifecycle(hub: &Arc<Hub>) {
    let mut state = lock(&hub.state);
    loop {
        if state.stopping {
            return;
        }
        let now = Instant::now();
        state.unhealthy.retain(|_, (until, _)| *until > now);
        let mut next: Option<Instant> = None;
        let mut expired = Vec::new();
        for (key, upstream) in &state.upstreams {
            if let Some(since) = lock(&upstream.state).idle_since {
                let deadline = since + hub.config.idle_timeout;
                if deadline <= now {
                    expired.push(key.clone());
                } else {
                    sooner(deadline, &mut next);
                }
            }
        }
        if !expired.is_empty() {
            let stopping: Vec<Arc<Upstream>> = expired
                .iter()
                .filter_map(|key| state.upstreams.remove(key))
                .collect();
            state.last_activity = now;
            drop(state);
            for upstream in stopping {
                stop_upstream(hub, &upstream, "idle");
            }
            state = lock(&hub.state);
            continue;
        }
        if state.upstreams.is_empty() && state.attaching == 0 {
            let grace = if state.ever_attached {
                hub.config.empty_grace
            } else {
                hub.config.startup_grace
            };
            let deadline = state.last_activity + grace;
            if deadline <= now {
                state.stopping = true;
                drop(state);
                // Wake the accept loop so it sees `stopping`.
                crate::warn_unrecorded(
                    "wake the MCP hub accept loop",
                    UnixStream::connect(&hub.config.paths.socket).map(drop),
                );
                return;
            }
            sooner(deadline, &mut next);
        }
        for (until, _) in state.unhealthy.values() {
            sooner(*until, &mut next);
        }
        state = match next {
            Some(deadline) => {
                hub.wake
                    .wait_timeout(state, deadline.saturating_duration_since(now))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => hub.wake.wait(state).unwrap_or_else(PoisonError::into_inner),
        };
    }
}
