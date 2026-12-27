//! Building a pacer.

use super::*;

impl UnattendedPacer {
    pub(crate) fn new(
        rate: UnlinkRate,
        clock: Box<dyn PacingClock>,
        pressure: Box<dyn PressureSignal>,
    ) -> Self {
        let installed_at = clock.now();
        Self {
            rate,
            disk_pressure: false,
            clock,
            pressure,
            batch_entries: PACING_BATCH_ENTRIES,
            in_batch: 0,
            batch_started: None,
            installed_at,
            limiter_slept: Duration::ZERO,
            memory_paused: Duration::ZERO,
            memory_warning_paused: Duration::ZERO,
            load_paused: Duration::ZERO,
            host_lock_waited: Duration::ZERO,
            bulk_charge_active: false,
            scan_batch_started: None,
            scan_limiter_slept: Duration::ZERO,
            host_directory: None,
            host_slot: None,
            host_slot_pins: 0,
            host_slot_held: Duration::ZERO,
            host_slot_slept: Duration::ZERO,
            judge_permit_waited: Duration::ZERO,
            deletion_refusal: None,
            host_slot_unavailable: false,
            host_busy_this_pass: false,
            summary: UnattendedPacingSummary {
                unlinks_per_second_limit: rate.limit(),
                ..UnattendedPacingSummary::default()
            },
        }
    }

    /// Serialise this pacer's deletions with every other worker on the
    /// machine through the locks in `directory`.
    pub(crate) fn with_host_directory(mut self, directory: Option<PathBuf>) -> Self {
        self.host_directory = directory;
        self
    }
}
