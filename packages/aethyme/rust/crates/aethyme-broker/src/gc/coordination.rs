//! One user, one host-state root. Tickets contain neither commands nor
//! checkout paths. Only an already-bound checker may open its own broker.
//! The existing broker request generations, never a ticket, own the work.
use super::worker_process::{HostWorkerSlot, try_host_artifact_worker_slot_in};
use crate::file_lock::{ExclusiveFileLock, ensure_real_directory, open_lock_file_nofollow};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

mod permits;
mod queue;
mod turn;
mod wake;
pub(crate) use permits::{auxiliary, heavy};
pub(super) use wake::{acknowledge_launch, before_spawn, wait_turn};
#[cfg(test)]
mod tests;

pub(crate) fn note(key: &'static str) {
    crate::phase_telemetry::add_keyed("maintenance_admission", key, Duration::ZERO);
}

/// One switch per host directory. Unknown values never enable the new
/// scheduler. No change to authority to run cleanup or remove a checkout.
pub(crate) fn enabled(host: &Path) -> bool {
    let path = host.join("maintenance-mode");
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 32)
    {
        return false;
    }
    std::fs::read_to_string(path).is_ok_and(|s| s.trim() == "enforce")
}

fn pressure() -> (bool, bool) {
    use crate::gc::unattended_pacing::{PressureSignal, SystemPressure};
    let p = SystemPressure::new().sample();
    (
        p.memory_elevated == Some(true),
        p.memory_warning == Some(true),
    )
}

pub(crate) fn should_yield(elapsed: Duration) -> bool {
    if cfg!(test) || elapsed < Duration::from_secs(30) {
        return false;
    }
    let Some(host) = crate::host_state::default_host_state_dir().filter(|h| enabled(h)) else {
        return false;
    };
    let (critical, warning) = pressure();
    critical || warning || queue::waiting(&host)
}
