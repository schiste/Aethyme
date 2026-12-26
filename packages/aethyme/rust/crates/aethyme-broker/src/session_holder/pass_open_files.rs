//! The open-file observation a pass shares.

use super::*;

impl RecordedHolderProcessTable {
    /// Is this pass still awaiting its first open-file observation?
    pub(crate) fn needs_initial_process_use_snapshot(&self) -> bool {
        self.process_use_snapshot.is_none()
    }

    /// Share one complete-or-unknown `lsof` observation across retirement
    /// candidates in this maintenance pass. An observation older than its
    /// two-second freshness bound is taken again, but at most once per
    /// [`PROCESS_USE_RESNAPSHOT_MIN_INTERVAL`] and
    /// [`PROCESS_USE_MAX_SNAPSHOTS_PER_PASS`] times per pass, and only while
    /// [`PROCESS_USE_RESNAPSHOT_MIN_BUDGET`] of the deadline remains: a
    /// system-wide `lsof` every two seconds for a whole pass is the kind of
    /// unthrottled background work that hurts the machine. When no fresh
    /// observation may be taken the answer is `None` and
    /// [`Self::process_use_throttled`] says that the pass, not the evidence,
    /// ran out; the caller retries the session next pass.
    pub(crate) fn process_use_snapshot_for_retirement(
        &mut self,
        root: &Path,
        deadline: Option<Instant>,
    ) -> Option<&crate::reclaim::OpenFileSnapshot> {
        self.process_use_throttled = false;
        let aged = self
            .process_use_snapshot
            .as_ref()
            .is_some_and(|(captured_at, _)| {
                captured_at.elapsed() > TASK_CLOSE_PROCESS_USE_SNAPSHOT_MAX_AGE
            });
        #[cfg(test)]
        let aged = if self.process_use_snapshot.is_some()
            && TEST_FORCE_PROCESS_USE_RESNAPSHOT.with(std::cell::Cell::get)
        {
            self.process_use_last_taken = None;
            true
        } else {
            aged
        };
        if aged {
            let room_for_another = deadline.is_none_or(|deadline| {
                deadline.saturating_duration_since(Instant::now())
                    >= PROCESS_USE_RESNAPSHOT_MIN_BUDGET
            });
            let interval_elapsed = self
                .process_use_last_taken
                .is_none_or(|taken| taken.elapsed() >= PROCESS_USE_RESNAPSHOT_MIN_INTERVAL);
            let under_cap = self.process_use_snapshots_taken < PROCESS_USE_MAX_SNAPSHOTS_PER_PASS;
            if !(room_for_another && interval_elapsed && under_cap) {
                crate::phase_telemetry::add("retirement_process_use_throttled", Duration::ZERO);
                self.process_use_throttled = true;
                return None;
            }
            self.process_use_snapshot = None;
        }
        if self.process_use_snapshot.is_none() {
            #[cfg(test)]
            if let Some(snapshot) = TEST_PROCESS_USE_QUEUE
                .with(|queue| queue.borrow_mut().pop_front())
                .or_else(|| TEST_PROCESS_USE_SNAPSHOT.with(|cell| cell.borrow().clone()))
            {
                self.record_process_use_take(Instant::now(), snapshot, Duration::ZERO);
                let (_, snapshot) = self.process_use_snapshot.as_ref()?;
                return Some(snapshot);
            }
            let budget = deadline.map_or(Duration::from_secs(10), |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if budget.is_zero() {
                return None;
            }
            let started = Instant::now();
            let snapshot = crate::reclaim::open_file_snapshot_under_with_budget(root, budget);
            self.record_process_use_take(started, snapshot, started.elapsed());
        }
        let (captured_at, snapshot) = self.process_use_snapshot.as_ref()?;
        (captured_at.elapsed() <= TASK_CLOSE_PROCESS_USE_SNAPSHOT_MAX_AGE).then_some(snapshot)
    }

    fn record_process_use_take(
        &mut self,
        captured_at: Instant,
        snapshot: crate::reclaim::OpenFileSnapshot,
        elapsed: Duration,
    ) {
        if self.process_use_snapshots_taken > 0 {
            crate::phase_telemetry::add("retirement_process_use_resnapshot", elapsed);
        } else {
            crate::phase_telemetry::add("retirement_process_use_snapshot", elapsed);
        }
        self.process_use_snapshots_taken += 1;
        self.process_use_last_taken = Some(captured_at);
        self.process_use_snapshot = Some((captured_at, snapshot));
    }

    /// Whether the last [`Self::process_use_snapshot_for_retirement`] answered
    /// `None` because this pass may not take another observation now.
    pub(crate) fn process_use_throttled(&self) -> bool {
        self.process_use_throttled
    }
}
