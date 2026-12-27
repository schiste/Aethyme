//! The back-to-back catch-up laps and their process.

use super::*;

impl Broker {
    /// Catch-up laps back to back: a lap that ends at its cap (`lap_max`)
    /// is followed at once by the next, at most `max_laps` laps and `total`
    /// wall time in all, so no gap opens until the next worker. Any other
    /// end (caught up, pressure, no progress, busy) stops.
    pub(crate) fn run_checkout_trash_catchup_laps(
        &self,
        host_dir: Option<&Path>,
        bounds: TrashCatchupBounds,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> Vec<TrashCatchupReport> {
        let started = Instant::now();
        let mut laps: Vec<TrashCatchupReport> = Vec::new();
        loop {
            let remaining = bounds.total.saturating_sub(started.elapsed());
            let lap = self.run_checkout_trash_catchup_lap(
                host_dir,
                remaining.min(bounds.lap_max),
                sample,
                bounds.until_empty,
            );
            let time_left = !bounds.total.saturating_sub(started.elapsed()).is_zero();
            let drained_laps = laps
                .iter()
                .filter(|lap| lap.end != TrashCatchupEnd::LaneBusy)
                .count();
            let mut wait = None;
            let mut again = false;
            if lap.end == TrashCatchupEnd::Cap && drained_laps + 1 < bounds.max_laps && time_left {
                // Another repository waiting for the lane gets it now
                // rather than after a further lap.
                if host_dir.is_some_and(|dir| self.another_repository_waits_for_catchup_lane(dir)) {
                    crate::phase_telemetry::add(
                        "checkout_trash_catchup_yielded_to_waiter",
                        std::time::Duration::ZERO,
                    );
                } else {
                    again = true;
                    crate::phase_telemetry::add(
                        "checkout_trash_catchup_next_lap",
                        std::time::Duration::ZERO,
                    );
                }
            } else if lap.end == TrashCatchupEnd::LaneBusy
                && !lap.lane_held_by_own_repository
                && time_left
                && let (Some(retry), Some(dir)) = (bounds.lane_retry, host_dir)
            {
                // Held by anything but this repository's own lane (another
                // repository's lane, or a holder line naming no repository):
                // wait for a turn within the bound, and say so, so a lane
                // holder hands over between laps.
                self.note_catchup_lane_waiter(dir);
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_lane_retry",
                    std::time::Duration::ZERO,
                );
                wait = Some(retry.min(bounds.total.saturating_sub(started.elapsed())));
                again = true;
            }
            laps.push(lap);
            if !again {
                break;
            }
            if let Some(wait) = wait {
                let _wait = crate::phase_telemetry::span("checkout_trash_catchup_lane_wait");
                std::thread::sleep(wait);
            }
        }
        laps
    }

    /// The body of the worker's catch-up lane process: its laps, then
    /// `checkout_trash_catchup` on this process's metric row, with the
    /// delay from `worker_started_ms` (the starting worker's start, epoch
    /// ms) to the first slice and the disk I/O policy the process set.
    pub(crate) fn run_checkout_trash_catchup_process(
        &self,
        host_dir: Option<&Path>,
        worker_started_ms: Option<i64>,
        io_policy: &'static str,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> Vec<TrashCatchupReport> {
        let process_started = Instant::now();
        // One lane process per repository, holding or waiting: a second one
        // (another worker run while the first still waits for another
        // repository's lane) ends at once.
        let repository_lock = host_dir.map(|dir| {
            crate::checkout_trash::try_catchup_lane_lock(
                &self.checkout_trash_repository_lane_lock_path(dir),
                self.main_root(),
            )
        });
        let _repository_lock = match repository_lock {
            Some(Ok(Some(lock))) => Some(lock),
            Some(Ok(None)) => {
                crate::phase_telemetry::add(
                    "checkout_trash_catchup_repository_lane_present",
                    std::time::Duration::ZERO,
                );
                return Vec::new();
            }
            Some(Err(_)) | None => None,
        };
        let laps =
            self.run_checkout_trash_catchup_laps(host_dir, TrashCatchupBounds::worker(), sample);
        let sum = |pick: fn(&TrashCatchupReport) -> u64| {
            laps.iter().map(pick).fold(0_u64, u64::saturating_add)
        };
        let drain_time = laps
            .iter()
            .map(|lap| lap.drain_time)
            .fold(std::time::Duration::ZERO, |total, time| {
                total.saturating_add(time)
            });
        let unlinks = sum(|lap| lap.unlinks as u64);
        let files_per_second = if drain_time.as_secs_f64() > 0.0 {
            (unlinks as f64 / drain_time.as_secs_f64()).round() as u64
        } else {
            0
        };
        let wall = process_started.elapsed().as_secs_f64();
        let drain_share_pct = if wall > 0.0 {
            (crate::checkout_trash::drain_time_this_process().as_secs_f64() * 100.0 / wall).round()
                as u64
        } else {
            0
        };
        let now = crate::clock::epoch_ms();
        let start_delay_ms = laps
            .iter()
            .find_map(|lap| lap.first_slice_at)
            .zip(worker_started_ms)
            .map(|(first, started)| {
                let first_ms = now
                    .saturating_sub(i64::try_from(first.elapsed().as_millis()).unwrap_or(i64::MAX));
                first_ms.saturating_sub(started).max(0)
            });
        // When this process started, relative to the worker that started it:
        // set whenever the worker's start reached the lane, even when no
        // slice ran (then `catchup_start_delay_ms` is null).
        let started_after_worker_ms = worker_started_ms.map(|started| {
            now.saturating_sub(
                i64::try_from(process_started.elapsed().as_millis()).unwrap_or(i64::MAX),
            )
            .saturating_sub(started)
            .max(0)
        });
        if laps
            .iter()
            .filter(|lap| lap.end != TrashCatchupEnd::LaneBusy)
            .count()
            > 1
        {
            crate::phase_telemetry::add(
                "checkout_trash_catchup_back_to_back",
                std::time::Duration::ZERO,
            );
        }
        // The lane is its own process: its unlinks are not in the worker's
        // pacer summary. Tell the paced pass that trash work is going on.
        if crate::gc::pass_pacing::trash_lane_left_activity(
            unlinks as usize,
            sum(|lap| lap.entries_removed as u64) as usize,
            laps.last()
                .is_some_and(|lap| lap.end == TrashCatchupEnd::Cap),
        ) {
            record_unattended_work_signal_in(self.store_ref());
        }
        crate::phase_telemetry::attach(
            "checkout_trash_catchup",
            serde_json::json!({
                "end_reason": laps.last().map_or("none", |lap| lap.end.as_str()),
                "io_policy": io_policy,
                "catchup_start_delay_ms": start_delay_ms,
                "lane_started_after_worker_ms": started_after_worker_ms,
                "laps": laps.len(),
                "slices": sum(|lap| u64::from(lap.slices)),
                "entries_removed": sum(|lap| lap.entries_removed as u64),
                "unlinks": unlinks,
                "bytes": sum(|lap| lap.bytes),
                "drain_ms": u64::try_from(drain_time.as_millis()).unwrap_or(u64::MAX),
                "elapsed_ms": u64::try_from(process_started.elapsed().as_millis())
                    .unwrap_or(u64::MAX),
                "files_per_second_observed": files_per_second,
                "busy_retries": sum(|lap| u64::from(lap.busy_retries)),
                "drain_share_pct": drain_share_pct,
            }),
        );
        laps
    }
}
