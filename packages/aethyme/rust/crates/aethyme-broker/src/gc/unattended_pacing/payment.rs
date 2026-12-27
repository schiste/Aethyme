//! Paying for unlinked and scanned entries.

use super::*;

impl UnattendedPacer {
    /// Sleep off whatever the last full batch finished ahead of its share of
    /// the bucket, never past the caller's deadline.
    pub(super) fn pay_batch(&mut self, started: Instant, deadline: Option<Instant>) {
        self.pay_entries(started, self.batch_entries, deadline);
    }

    /// Sleep off whatever `entries` unlinks begun at `started` finished
    /// ahead of their share of the bucket, never past the caller's deadline.
    pub(super) fn pay_entries(
        &mut self,
        started: Instant,
        entries: u32,
        deadline: Option<Instant>,
    ) {
        let Some(limit) = self.effective_limit() else {
            return;
        };
        let minimum = Duration::from_nanos(
            u64::from(entries).saturating_mul(1_000_000_000) / u64::from(limit.max(1)),
        );
        let now = self.clock.now();
        let Some(deficit) = minimum.checked_sub(now.saturating_duration_since(started)) else {
            return;
        };
        let sleep = cap_to_deadline(deficit, now, deadline);
        if !sleep.is_zero() {
            // The slot stays held: this sleep is what keeps the machine's one
            // deleter at the configured rate.
            self.sleep_noting_slot(sleep);
            self.limiter_slept += sleep;
        }
    }

    /// Sleep off what the last scan batch finished ahead of the scan rate,
    /// never past the deadline.
    pub(super) fn pay_scan_batch(
        &mut self,
        entries: u64,
        per_second: u32,
        deadline: Option<Instant>,
    ) {
        let Some(started) = self.scan_batch_started.take() else {
            return;
        };
        let minimum = Duration::from_nanos(
            entries.saturating_mul(1_000_000_000) / u64::from(per_second.max(1)),
        );
        let now = self.clock.now();
        let Some(deficit) = minimum.checked_sub(now.saturating_duration_since(started)) else {
            return;
        };
        let sleep = cap_to_deadline(deficit, now, deadline);
        if !sleep.is_zero() {
            self.clock.sleep(sleep);
            self.scan_limiter_slept += sleep;
        }
    }
}
