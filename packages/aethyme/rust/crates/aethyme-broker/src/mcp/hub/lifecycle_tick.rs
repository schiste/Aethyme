use super::*;

/// Whether `descriptor` has a connection to accept within `timeout`.
pub(super) fn wait_readable(descriptor: std::os::fd::RawFd, timeout: Duration) -> io::Result<bool> {
    let mut poll = libc::pollfd {
        fd: descriptor,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: `poll` is one valid pollfd and the count says so.
    match unsafe { libc::poll(&raw mut poll, 1, millis) } {
        -1 => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(error)
            }
        }
        0 => Ok(false),
        _ => Ok(true),
    }
}

/// The hub's socket is gone or is no longer the one it bound. Any other
/// failure to look (a transient error) is not a reason to exit.
pub(super) fn socket_lost(socket: &Path, identity: (u64, u64)) -> bool {
    match fs::symlink_metadata(socket) {
        Ok(metadata) => (metadata.dev(), metadata.ino()) != identity,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// Stop every upstream of a hub nobody can reach any more.
pub(super) fn stop_for_lost_state(hub: &Arc<Hub>) {
    let _span = crate::phase_telemetry::span("mcp_hub_state_lost_stop");
    eprintln!("aethyme mcp hub: its socket is gone; stopping upstreams and exiting");
    let upstreams: Vec<Arc<Upstream>> = {
        let mut state = lock(&hub.state);
        state.stopping = true;
        state
            .upstreams
            .drain()
            .map(|(_, upstream)| upstream)
            .collect()
    };
    for upstream in upstreams {
        stop_upstream(hub, &upstream, "state_lost");
    }
    hub.wake.notify_all();
}

pub(super) fn sooner(deadline: Instant, next: &mut Option<Instant>) {
    *next = Some(next.map_or(deadline, |current| current.min(deadline)));
}
