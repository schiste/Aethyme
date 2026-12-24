use super::*;

pub(super) fn start_wait() -> Duration {
    std::env::var(START_WAIT_ENV)
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(START_WAIT, Duration::from_millis)
}

/// Stops a `serve` child that `start` gave up on. It runs in its own session
/// (its pid is its group), so a slow start that finished binding after
/// `start` returned used to stay up for hours, owned by nobody. SIGTERM
/// first (the state file is removed on the way out), SIGKILL after a grace
/// period, and always reaped.
pub(super) fn stop_unanswered_child(mut child: Child) {
    let Ok(group) = libc::pid_t::try_from(child.id()) else {
        drop(child.kill());
        drop(child.wait());
        return;
    };
    for (signal, wait) in [(libc::SIGTERM, 3), (libc::SIGKILL, 5)] {
        // SAFETY: killpg takes no pointers; the group is our own child's
        // (setsid at spawn) and the child is not yet reaped.
        let _signalled = unsafe { libc::killpg(group, signal) };
        let deadline = Instant::now() + Duration::from_secs(wait);
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    drop(child.wait());
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Server names compare with `_` and `-` alike: agents name entries
/// `mordor_staging`, services.toml names them `mordor-staging`.
pub fn canonical_name(name: &str) -> String {
    name.replace('_', "-")
}
