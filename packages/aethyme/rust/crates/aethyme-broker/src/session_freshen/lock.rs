//! The per-session catch-up lock.

use super::*;

impl Broker {
    /// Hold the per-session catch-up lock, waiting a bounded time for another
    /// invocation to finish. `None` when it stayed busy or could not be taken:
    /// push and submit then skip freshening (`locked`) and sync refuses.
    pub(crate) fn session_freshen_lock(
        &self,
        session_id: i64,
    ) -> Option<crate::file_lock::ExclusiveFileLock> {
        // The override lets tests and impatient scripts shorten the wait.
        let wait = std::env::var("AETHYME_FRESHEN_LOCK_WAIT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map_or(FRESHEN_LOCK_WAIT, std::time::Duration::from_millis);
        self.session_freshen_lock_within(session_id, wait)
    }

    /// Like [`Self::session_freshen_lock`], waiting at most `wait`.
    pub(crate) fn session_freshen_lock_within(
        &self,
        session_id: i64,
        wait: std::time::Duration,
    ) -> Option<crate::file_lock::ExclusiveFileLock> {
        let _span = crate::phase_telemetry::span("session_freshen_lock_wait");
        let started = std::time::Instant::now();
        loop {
            match crate::file_lock::try_acquire_session_freshen_lock(self.main_root(), session_id) {
                Ok(Some(lock)) => return Some(lock),
                Ok(None) if started.elapsed() < wait => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Ok(None) | Err(_) => {
                    counter("session_freshen_lock_timeout");
                    return None;
                }
            }
        }
    }
}
