use super::*;

/// Start a new upstream, outside the hub lock. On failure the key is marked
/// unhealthy (a later attach starts privately) and waiters are woken.
pub(super) fn first_start(hub: &Arc<Hub>, upstream: &Arc<Upstream>) -> Result<(), String> {
    match start_with_retry(hub, upstream, Some(FIRST_START_RETRY_BUDGET)) {
        Ok(()) => Ok(()),
        Err(reason) => {
            let port_lease = {
                let mut state = lock(&upstream.state);
                state.phase.stop();
                state.init = Init::Failed(reason.clone());
                state.idle_since = Some(Instant::now());
                state.port = None;
                state.port_lease.take()
            };
            release_lease(port_lease);
            remove_token_directory(hub, upstream);
            upstream.ready.notify_all();
            eprintln!(
                "aethyme mcp hub: {}: could not start the upstream: {reason}",
                upstream.spec.name
            );
            hub.mark_unhealthy(upstream, &reason);
            hub.audit(upstream, "upstream_start_failed", Some(&reason));
            Err(reason)
        }
    }
}

/// Accept the client, answer its `initialize`, and register it with the
/// upstream that serves its protocol version (the given one, or a sibling
/// started for that version). `None` when it must start a private server
/// instead (the control line says why).
pub(super) fn attach_client(
    hub: &Arc<Hub>,
    upstream: &Arc<Upstream>,
    stream: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
) -> Option<(ClientId, Arc<Upstream>)> {
    let mut sibling = None;
    let attached = attach_client_to(hub, upstream, stream, reader, &mut sibling);
    if attached.is_none()
        && let Some(sibling) = sibling
    {
        settle_unattached_sibling(hub, &sibling);
    }
    attached
}

/// A sibling a client failed to attach to (it fell back, or the stream
/// broke) must not outlive its use: one whose initialize failed is stopped
/// and marked unhealthy, which frees its slot under the cap; any other starts
/// its idle clock when nothing is attached, so the reaper stops it.
pub(super) fn settle_unattached_sibling(hub: &Arc<Hub>, sibling: &Arc<Upstream>) {
    let failed = match &lock(&sibling.state).init {
        Init::Failed(reason) => Some(reason.clone()),
        _ => None,
    };
    if let Some(reason) = failed {
        hub.mark_unhealthy(sibling, &reason);
        stop_upstream(hub, sibling, &reason);
        return;
    }
    let mut state = lock(&sibling.state);
    if state.clients.is_empty() && !state.phase.stopped() {
        state.idle_since = Some(Instant::now());
    }
}
