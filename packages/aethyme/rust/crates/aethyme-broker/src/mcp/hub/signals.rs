use super::*;

/// Block the termination signals in this thread before any other thread
/// exists, so every thread inherits the mask and only the signal thread
/// receives them.
pub(super) fn block_termination_signals() -> io::Result<libc::sigset_t> {
    // SAFETY: `set` is a local fully initialized by sigemptyset; the calls
    // take valid pointers to it and change only this thread's mask.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, signal);
        }
        if libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(set)
    }
}

/// Block the hub's termination signals in the calling thread; `main` calls
/// it for `mcp hub serve` before anything else can start a thread.
pub fn block_signals_for_hub_process() -> io::Result<()> {
    block_termination_signals().map(drop)
}

/// Wait for a termination signal and stop every upstream before exiting.
pub(super) fn spawn_signal_thread(hub: &Arc<Hub>, set: libc::sigset_t) -> io::Result<()> {
    let signal_hub = Arc::clone(hub);
    thread::Builder::new()
        .name("mcp-hub-signals".into())
        .spawn(move || {
            let mut received: libc::c_int = 0;
            // SAFETY: `set` was initialized by block_termination_signals and
            // `received` is a valid writable location.
            let waited = unsafe { libc::sigwait(&set, &mut received) };
            if waited != 0 {
                return;
            }
            shutdown_on_signal(&signal_hub);
        })?;
    Ok(())
}

pub(super) fn shutdown_on_signal(hub: &Arc<Hub>) {
    let upstreams: Vec<Arc<Upstream>> = {
        let mut state = lock(&hub.state);
        state.stopping = true;
        state
            .upstreams
            .drain()
            .map(|(_, upstream)| upstream)
            .collect()
    };
    let mut groups = Vec::new();
    for upstream in &upstreams {
        let mut state = lock(&upstream.state);
        state.phase.stop();
        state.writer = None;
        if let Some(pid) = state.pid.take() {
            groups.push((Arc::clone(upstream), pid, state.generation));
        }
        if let Some(record) = state.record.take() {
            let _removed = fs::remove_file(record);
        }
    }
    for (_, pid, _) in &groups {
        send_signal(*pid, libc::SIGTERM);
    }
    thread::sleep(Duration::from_millis(500));
    for (upstream, pid, generation) in &groups {
        // Once reaped, the group id may belong to another process.
        if lock(&upstream.state).reaped < *generation {
            send_signal(*pid, libc::SIGKILL);
        }
    }
    let _removed = fs::remove_file(&hub.config.paths.socket);
    let _removed = fs::remove_file(&hub.config.paths.pid);
    std::process::exit(0);
}
