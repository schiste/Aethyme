//! One lap of the catch-up lane.

use super::*;

impl Broker {
    /// The continuing catch-up lane: while the trash is behind, drain it in
    /// slices of [`TRASH_CATCHUP_SLICE`] (the deleter lock held for one
    /// slice at most, then released for [`TRASH_CATCHUP_GAP`]) until it is
    /// no longer behind, `cap` is reached, a reading shows critical memory
    /// pressure (each slice also stops at once on one), or a slice makes no
    /// progress. Each slice is an ordinary paced drain: the single
    /// host-wide deleter, re-reading pressure every 2 s. One lane per host
    /// (`host_dir`'s [`TRASH_CATCHUP_LOCK_FILE`]). It holds no repository
    /// lock: the detached worker runs it after releasing its worker lock,
    /// so the next worker run (and its strip and retirement) starts as
    /// usual, and that run's drain takes the deleter lock between slices.
    #[cfg(test)]
    pub(crate) fn run_checkout_trash_catchup(
        &self,
        host_dir: Option<&Path>,
        cap: std::time::Duration,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> TrashCatchupReport {
        self.run_checkout_trash_catchup_lap(host_dir, cap, sample, false)
    }

    /// One catch-up lap, as described above; `until_empty` (the operator's
    /// `gc trash drain`) keeps draining while any entry is deletable, not
    /// only while the trash is behind.
    pub(crate) fn run_checkout_trash_catchup_lap(
        &self,
        host_dir: Option<&Path>,
        cap: std::time::Duration,
        sample: fn() -> crate::checkout_trash::HostPressure,
        until_empty: bool,
    ) -> TrashCatchupReport {
        let _span = crate::phase_telemetry::span("checkout_trash_catchup");
        let started = Instant::now();
        let end_at = started + cap;
        let mut report = TrashCatchupReport::new();
        // A retirement run probes the lane lock to see whether a lane is
        // live; a lane starting at that instant waits the probe out.
        let lane_lock = host_dir.and_then(|dir| {
            let path = dir.join(TRASH_CATCHUP_LOCK_FILE);
            let wait_until = Instant::now() + TRASH_CATCHUP_LANE_LOCK_WAIT;
            loop {
                match crate::checkout_trash::try_catchup_lane_lock(&path, self.main_root()) {
                    Ok(Some(lock)) => break Some(lock),
                    Ok(None) if Instant::now() < wait_until => {
                        std::thread::sleep(DELETER_LOCK_POLL);
                    }
                    Ok(None) | Err(_) => break None,
                }
            }
        });
        let (Some(dir), Some(_lane_lock)) = (host_dir, lane_lock) else {
            report.end = TrashCatchupEnd::LaneBusy;
            report.lane_held_by_own_repository =
                host_dir.is_some_and(|dir| self.checkout_trash_catchup_own_lane_live(dir));
            report.elapsed = started.elapsed();
            crate::phase_telemetry::add(
                "checkout_trash_catchup_end_lane_busy",
                std::time::Duration::ZERO,
            );
            return report;
        };
        self.clear_own_catchup_lane_waiter(dir);
        let deleter_lock = dir.join(crate::checkout_trash::DELETER_LOCK_FILE);
        let mut busy_since: Option<Instant> = None;
        let mut busy_streak = 0u32;
        // Foreground-first I/O: the disk policy this process had when the
        // lap began, and whether it has dropped to the throttle for
        // foreground work on a trash volume.
        let base_io_policy = crate::gc::current_io_policy();
        let mut io_yielding = false;
        report.end = loop {
            let now = Instant::now();
            if now >= end_at {
                break TrashCatchupEnd::Cap;
            }
            let rows = self.checkout_trash_rows();
            let foreground_active = crate::foreground_io::active_on(&trash_row_devices(&rows))
                || crate::file_lock::lifecycle_foreground_waiting(self.main_root());
            if foreground_active {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_yielded_to_foreground",
                    std::time::Duration::ZERO,
                );
            }
            if let Some(target) =
                crate::gc::trash_deleter_io_switch(base_io_policy, io_yielding, foreground_active)
                && crate::gc::set_trash_deleter_io_yield(target)
            {
                io_yielding = target;
            }
            let deletable = self.checkout_trash_deletable_backlog(&rows);
            let done = if until_empty {
                deletable.entries == 0
            } else {
                !deletable.behind(crate::clock::epoch_ms())
            };
            if done {
                break TrashCatchupEnd::CaughtUp;
            }
            if sample().memory_critical {
                break TrashCatchupEnd::Pressure;
            }
            let slice_started = Instant::now();
            report.first_slice_at.get_or_insert(slice_started);
            let drained = self.drain_checkout_trash_with(
                Some(&deleter_lock),
                (slice_started + TRASH_CATCHUP_SLICE).min(end_at),
                DrainOptions {
                    lock_wait: std::time::Duration::ZERO,
                    yield_on_memory_critical: true,
                    sample,
                    threads: crate::checkout_trash::TRASH_CATCHUP_THREADS,
                },
            );
            if drained.deleter_busy {
                report.busy_retries = report.busy_retries.saturating_add(1);
                let since = *busy_since.get_or_insert(slice_started);
                if since.elapsed() >= TRASH_CATCHUP_BUSY_MAX {
                    break TrashCatchupEnd::DeleterBusy;
                }
                busy_streak = busy_streak.saturating_add(1);
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_busy_backoff",
                    std::time::Duration::ZERO,
                );
                std::thread::sleep(
                    trash_catchup_busy_gap(busy_streak)
                        .min(end_at.saturating_duration_since(Instant::now())),
                );
                continue;
            }
            busy_since = None;
            busy_streak = 0;
            report.slices = report.slices.saturating_add(1);
            report.drain_time += slice_started.elapsed();
            report.entries_removed = report
                .entries_removed
                .saturating_add(drained.entries_removed);
            report.unlinks = report.unlinks.saturating_add(drained.unlinks);
            report.bytes = report.bytes.saturating_add(drained.bytes);
            report.rebind.merge(&drained.rebind);
            if drained.yielded_to_pressure {
                break TrashCatchupEnd::Pressure;
            }
            // A slice that only rebound rows made progress: the next slice
            // deletes them from the stored rows.
            if drained.entries_removed == 0
                && drained.rebind.rebound == 0
                && !drained.budget_stopped
            {
                break TrashCatchupEnd::NoProgress;
            }
            // Let a retirement drain (this repository's next run, or
            // another repository's) take the deleter lock; leave the disk to
            // foreground work for longer.
            let gap = if foreground_active {
                TRASH_CATCHUP_FOREGROUND_GAP
            } else {
                TRASH_CATCHUP_GAP
            };
            std::thread::sleep(gap.min(end_at.saturating_duration_since(Instant::now())));
        };
        if io_yielding && crate::gc::set_trash_deleter_io_yield(false) {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_io_restored",
                std::time::Duration::ZERO,
            );
        }
        report.elapsed = started.elapsed();
        crate::phase_telemetry::add(
            match report.end {
                TrashCatchupEnd::CaughtUp => "checkout_trash_catchup_end_caught_up",
                TrashCatchupEnd::Cap => "checkout_trash_catchup_end_cap",
                TrashCatchupEnd::Pressure => "checkout_trash_catchup_end_pressure",
                TrashCatchupEnd::NoProgress => "checkout_trash_catchup_end_no_progress",
                TrashCatchupEnd::DeleterBusy => "checkout_trash_catchup_end_deleter_busy",
                TrashCatchupEnd::LaneBusy => "checkout_trash_catchup_end_lane_busy",
            },
            std::time::Duration::ZERO,
        );
        report
    }
}
