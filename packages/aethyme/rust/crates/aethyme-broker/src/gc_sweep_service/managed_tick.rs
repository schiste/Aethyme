//! Claiming and reclaiming for a scheduled tick.

use super::*;

/// Kept alive for the managed tick so uninstall and control cannot remove or
/// change the generation while the sweep is running. The installer claim is
/// released around the broker open (which may block on the pool volume,
/// for instance on a privacy consent nobody can answer from a launchd job)
/// and taken again, with the plan and runtime re-verified, before the sweep.
#[cfg(target_os = "macos")]
pub(crate) struct ManagedTick {
    pub(super) plan: Plan,
    pub(super) bytes: Vec<u8>,
    pub(super) started_at_unix_ms: u64,
    pub(super) _claim: Option<crate::file_lock::ExclusiveFileLock>,
}

#[cfg(target_os = "macos")]
impl ManagedTick {
    /// Let refresh, install and control proceed while the broker opens.
    pub(crate) fn release_claim(&mut self) {
        self._claim = None;
    }

    /// Take the installer claim again (waiting up to [`RECLAIM_WAIT`]) and
    /// prove the generation this tick verified is still the installed one
    /// with the same verified runtime.
    pub(crate) fn reclaim(&mut self) -> io::Result<()> {
        let claim = reverify_claim(&self.plan, &self.bytes, RECLAIM_WAIT, verify_runtime)?;
        self._claim = Some(claim);
        Ok(())
    }

    /// Record a failed broker open: as this generation's pass only when the
    /// claim is retaken and the plan re-proven, else generation-free.
    pub(crate) fn record_open_failure(&mut self, error: &str) -> io::Result<()> {
        let (plan, bytes, started) = (&self.plan, &self.bytes, self.started_at_unix_ms);
        let claim = record_open_failure_with(plan, started, error, || {
            reverify_claim(plan, bytes, RECLAIM_WAIT, verify_runtime)
        })?;
        self._claim = claim;
        Ok(())
    }
}
