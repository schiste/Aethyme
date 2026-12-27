//! Nonblocking admission for optional scheduled jobs. A permit is owned
//! by the executing process, including when a lane outlives its launcher.
use super::*;

pub(crate) fn heavy(host: &Path) -> Result<Option<ExclusiveFileLock>, &'static str> {
    if !enabled(host) {
        return Ok(None);
    }
    if pressure().0 {
        note("critical");
        return Err("critical memory pressure");
    }
    if queue::waiting(host) {
        note("waiting_repo");
        return Err("a repository is waiting");
    }
    match try_host_artifact_worker_slot_in(Some(host.join("run"))) {
        HostWorkerSlot::Held(lock) => {
            note("heavy_granted");
            Ok(Some(lock))
        }
        HostWorkerSlot::Busy => {
            note("heavy_busy");
            Err("host maintenance busy")
        }
        HostWorkerSlot::Unavailable => {
            note("slot_unavailable");
            Err("host coordination unavailable")
        }
    }
}

pub(crate) fn auxiliary(name: &'static str) -> Result<Option<ExclusiveFileLock>, ()> {
    let Some(host) = crate::host_state::default_host_state_dir().filter(|h| enabled(h)) else {
        return Ok(None);
    };
    let (critical, warning) = pressure();
    if critical || (warning && name == "measurement.lock") {
        note("aux_pressure");
        return Err(());
    }
    let run = host.join("run");
    let result = ensure_real_directory(&run)
        .and_then(|()| open_lock_file_nofollow(&run.join(name)))
        .and_then(ExclusiveFileLock::try_acquire);
    match result {
        Ok(Some(lock)) => {
            note("aux_granted");
            Ok(Some(lock))
        }
        _ => {
            note("aux_deferred");
            Err(())
        }
    }
}
