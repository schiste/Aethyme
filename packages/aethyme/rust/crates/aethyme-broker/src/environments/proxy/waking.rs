//! Waking a routed environment on demand.

use super::{ProxyConfig, TOUCH_DEBOUNCE};
use crate::environments::routes::Route;
use crate::environments::store::EnvironmentStore;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// One environment wakes at a time; concurrent requests for it wait on the
/// same lock and then find it active.
pub(super) fn wake_lock(env_id: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let locks = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.entry(env_id.to_string()).or_default().clone()
}

pub(super) fn touch_debounced(root: &Path, env_id: &str) {
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let last = LAST.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = last.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let due = guard
        .get(env_id)
        .is_none_or(|at| at.elapsed() >= TOUCH_DEBOUNCE);
    if due {
        guard.insert(env_id.to_string(), Instant::now());
        crate::warn_unrecorded(
            "record proxied activity",
            super::super::activity::touch(root, env_id),
        );
    }
}

/// Wake `env_id` if it is parked. `Err` carries the reason for the 503.
/// The environment's current phase, read fresh from the store.
fn phase_of(config: &ProxyConfig, env_id: &str) -> Option<&'static str> {
    let store = EnvironmentStore::open_read_only(&config.store_path).ok()??;
    store.get(env_id).ok()?.map(|record| record.phase.as_str())
}

/// Hold the request while the environment is mid-transition: a redeploy
/// swap in progress (#1217), or stopping, waking or starting. Returns the
/// phase it settled in, or `None` if it did not settle in time.
pub(super) fn settle(config: &ProxyConfig, route: &Route) -> Option<&'static str> {
    let deadline = Instant::now() + Duration::from_secs(route.wake_timeout_seconds);
    loop {
        let swapping = super::super::shared::swap_in_progress(&config.root, &route.env_id);
        let phase = phase_of(config, &route.env_id)?;
        if !swapping && !matches!(phase, "stopping" | "waking" | "starting" | "provisioning") {
            return Some(phase);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
