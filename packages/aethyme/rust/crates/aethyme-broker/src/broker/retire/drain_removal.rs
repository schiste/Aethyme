//! Draining the checkout trash.

use super::*;

impl Broker {
    /// Drain this repository's recorded trash entries until `deadline`, as
    /// the one host-wide deleter (the lock lives in the host state
    /// directory). The lock is waited for at most [`DELETER_LOCK_WAIT`]
    /// (a continuing catch-up lane releases it between slices); when it
    /// stays held or cannot be taken, this run deletes nothing: there is
    /// never a second deleter.
    pub(crate) fn drain_checkout_trash(
        &self,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        let lock_path = self
            .storage_context()
            .host_state_dir
            .as_deref()
            .map(|dir| dir.join(crate::checkout_trash::DELETER_LOCK_FILE));
        self.drain_checkout_trash_with(
            lock_path.as_deref(),
            deadline,
            DrainOptions {
                lock_wait: DELETER_LOCK_WAIT,
                ..DrainOptions::default()
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn drain_checkout_trash_with_lock(
        &self,
        lock_path: Option<&Path>,
        deadline: Instant,
    ) -> crate::checkout_trash::TrashDrainReport {
        self.drain_checkout_trash_with(lock_path, deadline, DrainOptions::default())
    }

    pub(super) fn drain_checkout_trash_with(
        &self,
        lock_path: Option<&Path>,
        deadline: Instant,
        options: DrainOptions,
    ) -> crate::checkout_trash::TrashDrainReport {
        let mut rows = self.checkout_trash_rows();
        let pending = crate::checkout_trash::rows_awaiting_deletion(&rows);
        let Some(first) = rows.keys().next().cloned() else {
            return crate::checkout_trash::TrashDrainReport::default();
        };
        let wait_until = deadline.min(Instant::now() + options.lock_wait);
        let lock = lock_path.and_then(|path| {
            loop {
                match crate::checkout_trash::try_deleter_lock(path) {
                    Ok(Some(lock)) => break Some(lock),
                    Ok(None) if Instant::now() < wait_until => {
                        std::thread::sleep(DELETER_LOCK_POLL);
                    }
                    Ok(None) | Err(_) => break None,
                }
            }
        });
        let Some(_lock) = lock else {
            crate::phase_telemetry::add("checkout_trash_deleter_busy", std::time::Duration::ZERO);
            return crate::checkout_trash::TrashDrainReport {
                entries_pending: pending,
                oldest_pending_created_ms: crate::checkout_trash::TrashBacklog::of(&rows)
                    .oldest_created_ms,
                deleter_busy: true,
                ..crate::checkout_trash::TrashDrainReport::default()
            };
        };
        let before = rows.clone();
        let now_ms = crate::clock::epoch_ms();
        let backlog = self.checkout_trash_deletable_backlog(&rows);
        let need = crate::checkout_trash::DrainNeed::of(
            self.checkout_trash_below_headroom(&first),
            backlog.behind(now_ms),
        );
        let ceiling = crate::gc::unattended_pacing::explicit_unlink_limit(self.main_root());
        let threads = options.threads.max(1);
        let make_pacer = || {
            let pacer = crate::checkout_trash::DrainPacer::for_need(need, options.sample)
                .with_ceiling(ceiling)
                .with_share(threads);
            if options.yield_on_memory_critical {
                pacer.yielding_on_memory_critical()
            } else {
                pacer
            }
        };
        let drain_started = Instant::now();
        let mut report = if threads > 1 {
            let trash_dirs = rows.keys().cloned().collect::<Vec<_>>();
            crate::checkout_trash::drain_trash_parallel(
                &mut rows,
                deadline,
                make_pacer,
                threads,
                None,
                || crate::checkout_trash::trash_volumes_available(&trash_dirs),
            )
        } else {
            crate::checkout_trash::drain_trash_paced(&mut rows, deadline, &mut make_pacer())
        };
        // Entries recorded by another process during the drain are kept:
        // only what this run removed, forgot, confirmed or counted is
        // applied, atomically.
        let applied = self.update_meta_json(
            CHECKOUT_RETIREMENT_TRASH_ROWS_KEY,
            |current: &mut crate::checkout_trash::TrashRows| {
                crate::checkout_trash::apply_drain_rows(current, &before, &rows);
            },
        );
        crate::warn_unrecorded("record the checkout trash drain", applied);
        let after = self.checkout_trash_rows();
        report.entries_pending = crate::checkout_trash::rows_awaiting_deletion(&after);
        report.oldest_pending_created_ms =
            crate::checkout_trash::TrashBacklog::of(&after).oldest_created_ms;
        let elapsed_ms = u64::try_from(drain_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let pace = report
            .pace
            .unwrap_or(crate::checkout_trash::DeleterPace::Steady);
        let observed_rate = u64::try_from(report.unlinks)
            .unwrap_or(u64::MAX)
            .saturating_mul(1_000)
            .checked_div(elapsed_ms)
            .unwrap_or(0);
        let backlog_oldest_age_s = backlog.oldest_age_ms(now_ms).map(|age| age / 1_000);
        let final_pace = report
            .final_pace
            .map(crate::checkout_trash::DeleterPace::as_str);
        let oldest_pending_age_s = report
            .oldest_pending_created_ms
            .map(|created| now_ms.saturating_sub(created).max(0) / 1_000);
        let ceiling_applied = report.configured_ceiling.is_some_and(|ceiling| {
            pace.unlinks_per_second()
                .is_some_and(|uncapped| ceiling < uncapped)
        });
        if ceiling_applied {
            crate::phase_telemetry::add(
                "checkout_trash_configured_ceiling_applied",
                std::time::Duration::ZERO,
            );
        }
        crate::phase_telemetry::attach(
            "checkout_trash_drain",
            serde_json::json!({
                "backlog_entries": backlog.entries,
                "backlog_oldest_age_s": backlog_oldest_age_s,
                "need": need.as_str(),
                "initial_pace": pace.as_str(),
                "initial_unlinks_per_second": report.initial_unlinks_per_second,
                "configured_ceiling": report.configured_ceiling,
                "ceiling_applied": ceiling_applied,
                "final_pace": final_pace,
                "pace_changes": report.pace_changes,
                "entries_removed": report.entries_removed,
                "unlinks": report.unlinks,
                "bytes": report.bytes,
                "rebound": report.rebind.rebound,
                "rebind_refused": &report.rebind.refused,
                "elapsed_ms": elapsed_ms,
                "unlinks_per_second_observed": observed_rate,
                "passed_over": {
                    "in_use": report.entries_in_use,
                    "in_use_by_deleter": report.in_use_by_deleter,
                    "failed": report.failed.len(),
                    "unrecognized": report.unrecognized,
                },
                "budget_stopped": report.budget_stopped,
                "process_use_unknown": report.process_use_unknown,
                "end_reason": report.end_reason(),
                "threads": threads,
                "io_policy": crate::gc::current_io_policy(),
                "entries_pending": report.entries_pending,
                "oldest_pending_age_s": oldest_pending_age_s,
            }),
        );
        report
    }

    /// The backlog the deleter can work on: `rows` less the entries the last
    /// run passed over because a process still used them (they stay in the
    /// advice evidence, not in the pace or share decision).
    pub(crate) fn checkout_trash_deletable_backlog(
        &self,
        rows: &crate::checkout_trash::TrashRows,
    ) -> crate::checkout_trash::TrashBacklog {
        let in_use = self
            .checkout_retirement_progress()
            .trash_in_use_entries
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        crate::checkout_trash::TrashBacklog::deletable(rows, &in_use)
    }
}
