//! One retirement pass.

use super::*;

impl Broker {
    /// One retirement pass under the GC lock, which it waits for at most
    /// [`SESSION_RETIREMENT_GC_LOCK_WAIT`]. `None` when it did not run;
    /// `yielded` is then set when a foreground command announced it waits
    /// for the lock: the pass never takes the lock ahead of such a waiter,
    /// which would make it refuse after `GC_LOCK_FOREGROUND_WAIT`.
    pub(in super::super) fn session_retirement_recovery_pass(
        &mut self,
        request_generation: i64,
        deadline: Instant,
        yielded: &mut bool,
    ) -> Result<Option<(crate::AutoCleanupReport, GcLock)>, BrokerOpError> {
        let root = self.main_root().to_path_buf();
        let lock_started = Instant::now();
        let lock_deadline = deadline.min(lock_started + SESSION_RETIREMENT_GC_LOCK_WAIT);
        let lock = loop {
            if foreground_gc_lock_waiter(&root).is_some() {
                crate::phase_telemetry::add(
                    "session_retirement_gc_lock_yielded_to_foreground",
                    Duration::ZERO,
                );
                *yielded = true;
                break None;
            }
            if let Ok(lock) = GcLock::acquire(&root) {
                break Some(lock);
            }
            let now = Instant::now();
            if now >= lock_deadline {
                break None;
            }
            std::thread::sleep(SESSION_RETIREMENT_GC_LOCK_POLL.min(lock_deadline - now));
        };
        crate::phase_telemetry::add("session_retirement_gc_lock_wait", lock_started.elapsed());
        let Some(_lock) = lock else {
            if !*yielded {
                crate::phase_telemetry::add("session_retirement_gc_lock_busy", Duration::ZERO);
            }
            return Ok(None);
        };
        let (requested, completed) = self.session_retirement_request_state()?;
        if requested != request_generation || completed >= request_generation {
            return Ok(None);
        }
        self.retire_abandoned_sessions_for_recovery(Some(deadline))
            .map(|report| Some((report, _lock)))
    }
}
