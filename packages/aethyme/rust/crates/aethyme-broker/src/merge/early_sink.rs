//! Printing the early gate run's progress.

use super::*;

impl crate::gates::GateProgressSink for EarlyGateProgress {
    fn report(&self, line: &str) {
        eprintln!("{line}");
    }

    fn early_verification_cancelled(&self) -> Option<bool> {
        Some(self.0.load(std::sync::atomic::Ordering::Acquire))
    }
}
