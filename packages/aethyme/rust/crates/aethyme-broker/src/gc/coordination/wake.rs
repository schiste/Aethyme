//! Foreground callers never wait or walk the queue. The first detached
//! checker is the wake for its own repository. It waits without a broker,
//! DB transaction, Git process, lifecycle lock or worker permit.
use super::*;

pub(in crate::gc) fn before_spawn(host: Option<&Path>, root: &Path) -> bool {
    let Some(host) = host else {
        note("host_unavailable");
        return false;
    };
    if !enabled(host) {
        note("legacy");
        return false;
    }
    let Ok(path) = queue::path(host, root) else {
        note("queue_unavailable");
        return true;
    };
    match open_lock_file_nofollow(&path).and_then(ExclusiveFileLock::try_acquire) {
        Ok(None) => {
            note("wake_coalesced");
            true
        }
        Err(_) => {
            note("ticket_unavailable");
            true
        }
        Ok(Some(_)) => {
            if super::super::host_artifact_worker_is_running_in(Some(host.join("run"))) {
                note("busy_wake_requested");
            }
            false
        }
    }
}

thread_local! { static DISPATCHING: std::cell::Cell<bool> = const {std::cell::Cell::new(false)}; }
pub(in crate::gc) struct Turn {
    _ticket: queue::Ticket,
    _dispatch: ExclusiveFileLock,
}

/// None means no work for this process. Some(None) preserves the old path.
pub(in crate::gc) fn wait_turn(root: &Path) -> Option<Option<Turn>> {
    let Some(host) = crate::host_state::default_host_state_dir().filter(|h| enabled(h)) else {
        return Some(None);
    };
    let path = queue::path(&host, root).ok()?;
    let ticket = queue::take(path.clone()).ok()??;
    let dir = path.parent()?;
    let started = Instant::now();
    let mut pause = Duration::from_millis(250);
    let _span = crate::phase_telemetry::span("maintenance_wait_for_turn");
    loop {
        if !enabled(&host) || started.elapsed() > Duration::from_secs(6 * 3600) {
            note("wake_expired");
            return None;
        }
        let (critical, warning) = pressure();
        let foreground = started.elapsed() < Duration::from_secs(30)
            && crate::foreground_io::device_of(root)
                .is_some_and(|device| crate::foreground_io::active_on(&[device]));
        if !critical
            && !foreground
            && (!warning || started.elapsed() >= Duration::from_secs(10))
            && !queue::ahead(dir, Some(&ticket)).ok()?
            && let Some(dispatch) = open_lock_file_nofollow(&dir.join("dispatch.lock"))
                .and_then(ExclusiveFileLock::try_acquire)
                .ok()?
        {
            match try_host_artifact_worker_slot_in(Some(host.join("run"))) {
                HostWorkerSlot::Held(_) => {
                    DISPATCHING.set(true);
                    note("turn_granted");
                    return Some(Some(Turn {
                        _ticket: ticket,
                        _dispatch: dispatch,
                    }));
                }
                HostWorkerSlot::Unavailable => {
                    note("slot_unavailable");
                    return None;
                }
                HostWorkerSlot::Busy => {}
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_secs(10));
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        DISPATCHING.set(false);
    }
}

pub(in crate::gc) fn acknowledge_launch(host: Option<&Path>) {
    let Some(host) = host.filter(|_| DISPATCHING.get()) else {
        return;
    };
    for _ in 0..40 {
        if super::super::host_artifact_worker_is_running_in(Some(host.join("run"))) {
            note("worker_started");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    note("handoff_unconfirmed");
}
