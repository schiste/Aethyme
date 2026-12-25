//! The state of one run of the step: stopping, pausing and sweeping.

use super::*;

/// The per-pass state of the step.
pub(super) struct Step<'a> {
    pub(super) max_age: Duration,
    pub(super) now_ms: u64,
    pub(super) deadline: Instant,
    pub(super) pace: Duration,
    pub(super) lock: Option<&'a mut WorkerLock>,
    pub(super) report: ArtifactAgeReport,
}

impl Step<'_> {
    pub(super) fn stopped(&mut self) -> bool {
        if self.report.stop != "done" {
            return true;
        }
        if self
            .lock
            .as_deref()
            .is_some_and(|lock| lock.lost() || !lock.held())
        {
            self.report.stop = "lock_lost".into();
            return true;
        }
        if Instant::now() >= self.deadline {
            self.report.stop = "deadline".into();
            return true;
        }
        false
    }

    pub(super) fn outcome(&mut self, class: &str) -> &mut ClassOutcome {
        self.report.classes.entry(class.to_string()).or_default()
    }

    pub(super) fn pause(&self) {
        if !self.pace.is_zero() {
            std::thread::sleep(self.pace);
        }
    }

    /// Remove staged leftovers of earlier interrupted removals.
    pub(super) fn sweep(&mut self, staged: &[PathBuf]) {
        for path in staged {
            if self.stopped() {
                return;
            }
            self.delete(path);
        }
    }
}
