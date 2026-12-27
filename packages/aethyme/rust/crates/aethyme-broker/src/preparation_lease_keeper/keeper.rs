//! Renewing a lease while work runs.

use super::*;

impl LeaseKeeper {
    /// Renew `grant` in the host resource database at `db_path` until
    /// stopped: every third of `ttl_seconds`, and at least every
    /// [`super::PREPARATION_RENEWAL_INTERVAL`].
    pub(crate) fn start(db_path: PathBuf, grant: HostResourceGrant, ttl_seconds: u64) -> Self {
        let (stop, stopped) = mpsc::channel::<()>();
        let interval = interval_for(ttl_seconds);
        // Spans are thread-local: record the keeper's into the command's.
        let recorder = crate::phase_telemetry::active();
        let thread = std::thread::Builder::new()
            .name("prepare-lease-keeper".into())
            .spawn(move || {
                let _telemetry = recorder.map(crate::phase_telemetry::install);
                keep(&db_path, &grant, ttl_seconds, interval, &stopped)
            })
            .ok();
        if thread.is_none() {
            crate::phase_telemetry::add("prepare_lease_keeper_unavailable", Duration::ZERO);
        }
        Self {
            stop: Some(stop),
            thread,
        }
    }

    /// Stop renewing and say what was done.
    pub(crate) fn stop(mut self) -> KeeperReport {
        self.join()
    }

    pub(super) fn join(&mut self) -> KeeperReport {
        drop(self.stop.take());
        self.thread
            .take()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default()
    }
}
