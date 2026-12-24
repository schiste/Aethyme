use super::*;

pub(super) fn attach_spec(
    hub: &Arc<Hub>,
    mut stream: UnixStream,
    mut reader: BufReader<UnixStream>,
    key: String,
    spec: Spec,
) {
    let refuse = |stream: &mut UnixStream, reason: &str| {
        crate::warn_unrecorded(
            "refuse an MCP hub attach",
            stream.write_all(&hello_reply(false, Some(reason))),
        );
    };
    let name = spec.name.clone();
    let digest = spec.digest.clone();
    // Only the hub's bookkeeping happens under its lock; the spawn, the lease
    // and audit events happen after.
    let decided: Result<(Arc<Upstream>, bool), &str> = {
        let mut state = lock(&hub.state);
        state.last_activity = Instant::now();
        if state.stopping {
            Err("stopping")
        } else if state
            .unhealthy
            .get(&key)
            .is_some_and(|(until, _)| *until > Instant::now())
        {
            Err("unhealthy")
        } else {
            let found = state.upstreams.get(&key).map(Arc::clone);
            match found {
                Some(upstream) if upstream.spec.digest != digest => Err("spec_mismatch"),
                Some(upstream) => {
                    state.attaching += 1;
                    state.ever_attached = true;
                    lock(&upstream.state).idle_since = None;
                    Ok((upstream, false))
                }
                None => {
                    let upstream = new_upstream(hub, &key, spec);
                    state.upstreams.insert(key.clone(), Arc::clone(&upstream));
                    state.attaching += 1;
                    state.ever_attached = true;
                    Ok((upstream, true))
                }
            }
        }
    };
    let (upstream, created) = match decided {
        Ok(decided) => decided,
        Err(reason) => {
            hub.fallback(&key, &name, reason);
            refuse(&mut stream, reason);
            return;
        }
    };
    let release_attaching = |hub: &Arc<Hub>| {
        let mut state = lock(&hub.state);
        state.attaching = state.attaching.saturating_sub(1);
        state.last_activity = Instant::now();
        drop(state);
        hub.wake.notify_all();
    };
    if created && let Err(reason) = first_start(hub, &upstream) {
        release_attaching(hub);
        hub.fallback(&key, &name, &reason);
        refuse(&mut stream, &reason);
        return;
    }
    let http = upstream.spec.http_path.is_some();
    let attached = if http {
        attach_http_client(hub, &upstream, &mut stream).map(|id| (id, Arc::clone(&upstream)))
    } else {
        attach_client(hub, &upstream, &mut stream, &mut reader)
    };
    // A split client left its first upstream without a client of its own.
    for candidate in [&upstream]
        .into_iter()
        .chain(attached.as_ref().map(|(_, used)| used))
    {
        let mut upstream_state = lock(&candidate.state);
        if upstream_state.clients.is_empty() && !upstream_state.phase.stopped() {
            upstream_state.idle_since = Some(Instant::now());
        }
    }
    release_attaching(hub);
    let Some((client, upstream)) = attached else {
        return;
    };
    if http {
        // The client talks HTTP to the upstream; this connection only says
        // it is still there. Anything it sends is ignored.
        crate::warn_unrecorded(
            "hold an MCP HTTP client connection",
            io::copy(&mut reader, &mut io::sink()),
        );
    } else {
        serve_client(hub, &upstream, client, &mut reader);
    }
    client_gone(hub, &upstream, client, &stream);
}
