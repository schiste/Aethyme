//! Judging permits and the pressure check.

use super::*;

impl UnattendedPacer {
    /// Take one of the [`HOST_JUDGING_PERMITS`] host-wide judging permits,
    /// waiting at most [`HOST_JUDGING_PERMIT_WAIT`]. `Ok(None)` means judging
    /// is not bounded here (no host directory, or its lock files cannot be
    /// opened); `Err(())` that every permit stayed taken.
    pub(super) fn take_judging_permit(
        &mut self,
    ) -> Result<Option<crate::file_lock::ExclusiveFileLock>, ()> {
        let Some(directory) = self.host_directory.clone() else {
            return Ok(None);
        };
        if std::fs::create_dir_all(&directory).is_err() {
            return Ok(None);
        }
        let mut waited = Duration::ZERO;
        loop {
            let mut unavailable = 0;
            for index in 0..HOST_JUDGING_PERMITS {
                let path = directory.join(format!("{HOST_JUDGING_LOCK_PREFIX}{index}.lock"));
                match crate::file_lock::open_lock_file(&path)
                    .and_then(crate::file_lock::ExclusiveFileLock::try_acquire)
                {
                    Ok(Some(lock)) => {
                        self.judge_permit_waited += waited;
                        return Ok(Some(lock));
                    }
                    Ok(None) => {}
                    Err(_) => unavailable += 1,
                }
            }
            if unavailable == HOST_JUDGING_PERMITS {
                self.judge_permit_waited += waited;
                return Ok(None);
            }
            if waited >= HOST_JUDGING_PERMIT_WAIT {
                self.judge_permit_waited += waited;
                self.summary.judge_permit_busy = self.summary.judge_permit_busy.saturating_add(1);
                return Err(());
            }
            let step =
                HOST_JUDGING_PERMIT_POLL.min(HOST_JUDGING_PERMIT_WAIT.saturating_sub(waited));
            self.clock.sleep(step);
            waited += step;
        }
    }

    pub(super) fn effective_limit(&self) -> Option<u32> {
        if self.disk_pressure && !self.bulk_charge_active {
            None
        } else {
            self.rate.limit()
        }
    }

    /// The check before an unattended removal starts: pause while memory
    /// pressure lasts, wait at most [`LOAD_GATE_WAIT`] for elevated load to
    /// clear.
    pub(super) fn pressure_check(&mut self, deadline: Option<Instant>) -> PressureVerdict {
        self.checked_wait(deadline, LOAD_GATE_WAIT)
    }

    /// [`Self::wait_out_pressure`], counting a memory back-off as a yield.
    pub(super) fn checked_wait(
        &mut self,
        deadline: Option<Instant>,
        load_wait: Duration,
    ) -> PressureVerdict {
        let verdict = self.wait_out_pressure(deadline, load_wait);
        if verdict == PressureVerdict::MemoryBackoff {
            self.summary.pressure_yields = self.summary.pressure_yields.saturating_add(1);
        }
        verdict
    }
}
