use super::*;

/// What a client may send as `protocolVersion` and still get an upstream of
/// its own: 1 to 32 of `[0-9A-Za-z._-]` (real versions are dates).
pub(super) fn valid_protocol(version: &str) -> bool {
    (1..=32).contains(&version.len())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// A client-supplied token kept short and printable for an audit event.
pub(super) fn printable(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_graphic)
        .take(32)
        .collect()
}

/// The upstream of `base`'s server that speaks `requested`: started on the
/// first request for that version and shared by every later client of it,
/// under the same idle reaping, crash backoff and unhealthy marks as any
/// upstream. `Err(reason)` when the server already has its cap of them, or
/// the sibling cannot start: the client then falls back as before.
pub(super) fn protocol_upstream(
    hub: &Arc<Hub>,
    base: &Arc<Upstream>,
    requested: Option<&str>,
) -> Result<Arc<Upstream>, String> {
    let _span = crate::phase_telemetry::span("mcp_hub_protocol_split");
    // An absent version and a client's literal "none" are different keys.
    let encoded = requested.map_or_else(|| "-".to_string(), |version| format!("v:{version}"));
    let version = requested.unwrap_or("none");
    let digest = Sha256::digest(format!("{}\0{encoded}", base.family).as_bytes());
    let key = format!("{digest:x}")[..16].to_string() + "~" + &base.family;
    let created = {
        let mut state = lock(&hub.state);
        if state
            .unhealthy
            .get(&key)
            .is_some_and(|(until, _)| *until > Instant::now())
        {
            return Err("unhealthy".into());
        }
        if let Some(found) = state.upstreams.get(&key) {
            lock(&found.state).idle_since = None;
            (Arc::clone(found), false)
        } else {
            let siblings = state
                .upstreams
                .values()
                .filter(|upstream| upstream.family == base.family)
                .count();
            if siblings >= hub.config.max_protocol_upstreams {
                return Err("protocol_version".into());
            }
            let upstream = new_upstream_in(hub, &key, &base.family, base.spec.clone());
            state.upstreams.insert(key.clone(), Arc::clone(&upstream));
            (upstream, true)
        }
    };
    let (upstream, created) = created;
    if created {
        first_start(hub, &upstream)?;
        hub.audit(
            &upstream,
            "protocol_split",
            Some(&format!("protocol_version={}", printable(version))),
        );
    }
    hub.count(&upstream.key, |counters| {
        counters.name = upstream.spec.name.clone();
        counters.protocol_splits += 1;
    });
    Ok(upstream)
}
