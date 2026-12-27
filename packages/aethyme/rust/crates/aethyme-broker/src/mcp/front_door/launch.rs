use super::*;

impl Shared {
    /// The resolved launch for `name`, cached for [`FrontDoorConfig::resolve_ttl`]. A changed
    /// identity stops the previous HTTP upstream.
    pub(super) fn launch(&self, name: &str) -> Result<Option<ServerLaunch>, String> {
        {
            let mut launches = lock(&self.launches);
            if let Some(entry) = launches.get_mut(name)
                && entry.resolved_at.elapsed() < self.config.resolve_ttl
            {
                entry.last_used = Instant::now();
                return entry.launch.clone();
            }
        }
        let _span = crate::phase_telemetry::span("mcp_front_door_resolve");
        let resolved = self.resolver.resolve(name);
        let identity = match &resolved {
            Ok(Some(ServerLaunch::Http { identity, .. })) => Some(identity.clone()),
            _ => None,
        };
        let mut launch = resolved;
        let mut in_flight = 0;
        let mut replaced: Option<Arc<dyn HttpUpstream>> = None;
        {
            let mut launches = lock(&self.launches);
            if let Some(old) = launches.remove(name) {
                in_flight = old.in_flight;
                if let Ok(Some(ServerLaunch::Http {
                    identity: old_identity,
                    upstream: old_upstream,
                })) = old.launch
                {
                    if identity.as_deref() == Some(old_identity.as_str()) {
                        // Same configuration: keep the running upstream.
                        launch = Ok(Some(ServerLaunch::Http {
                            identity: old_identity,
                            upstream: old_upstream,
                        }));
                    } else {
                        replaced = Some(old_upstream);
                    }
                }
            }
            launches.insert(
                name.to_string(),
                Launched {
                    resolved_at: Instant::now(),
                    launch: launch.clone(),
                    last_used: Instant::now(),
                    in_flight,
                },
            );
        }
        // Stopping can take seconds: never under the lock.
        if let Some(old) = replaced {
            old.stop();
        }
        launch
    }

    pub(super) fn track(&self, name: &str, delta: isize) {
        if let Some(entry) = lock(&self.launches).get_mut(name) {
            entry.in_flight = entry.in_flight.saturating_add_signed(delta);
            entry.last_used = Instant::now();
        }
    }

    pub(super) fn drop_session(&self, id: &str) {
        if let Some(session) = lock(&self.sessions).remove(id) {
            session.close();
            self.counters
                .sessions_closed
                .fetch_add(1, Ordering::Relaxed);
        }
    }
}
