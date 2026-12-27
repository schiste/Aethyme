//! One lap over closed sessions.

use super::*;

impl Broker {
    /// One retirement lap from its cursor until `deadline`: over closed
    /// sessions, or (`cleaned`) over sessions already recorded as cleaned
    /// whose checkout folder is still on disk. `Ok(true)` when the lap
    /// reached its end (the cursor wraps).
    pub(super) fn retirement_lap(
        &mut self,
        run: &mut RetireRun,
        report: &mut CheckoutRetirementReport,
        cleaned: bool,
        deadline: Instant,
    ) -> Result<bool, BrokerOpError> {
        let _span = crate::phase_telemetry::span(if cleaned {
            "checkout_retirement_cleaned_lap"
        } else {
            "checkout_retirement_closed_lap"
        });
        let cursor_key = if cleaned {
            CHECKOUT_RETIREMENT_CLEANED_CURSOR_KEY
        } else {
            CHECKOUT_RETIREMENT_CURSOR_KEY
        };
        let mut complete = false;
        let mut stop = "deadline";
        self.discard_stale_keeps();
        if !crate::sandbox_context::current_process_sandboxed() {
            // A lap that can write has run: the stand-down is over, and
            // `broker status` knows when the last one ran.
            let now = crate::clock::epoch_ms();
            if self.checkout_retirement_sandboxed_at_ms().is_some() {
                crate::warn_unrecorded(
                    "clear the sandboxed retirement stand-down",
                    self.store_ref()
                        .meta_set(CHECKOUT_RETIREMENT_SANDBOXED_KEY, "0"),
                );
            }
            if now.saturating_sub(self.checkout_retirement_unsandboxed_lap_ms().unwrap_or(0))
                >= UNSANDBOXED_LAP_RECORD_GAP_MS
            {
                crate::warn_unrecorded(
                    "record the unsandboxed retirement lap",
                    self.store_ref()
                        .meta_set(CHECKOUT_RETIREMENT_UNSANDBOXED_LAP_KEY, &now.to_string()),
                );
            }
        }
        let superseded: std::collections::BTreeMap<i64, i64> =
            self.meta_json(CHECKOUT_RETIREMENT_SUPERSEDED_KEY);
        let mut newly_superseded = std::collections::BTreeMap::new();
        let mut listing = super::super::strip::PoolListing::default();
        let adopted_days =
            crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS.configured(self.main_root());
        let mut cursor = self
            .store_ref()
            .meta_get(cursor_key)
            .ok()
            .flatten()
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        'lap: loop {
            if Instant::now() >= deadline {
                break;
            }
            let page = if cleaned {
                self.store_ref()
                    .cleaned_spawned_sessions_after(cursor, RETIRE_PAGE)?
            } else {
                self.closed_sessions_page(cursor, adopted_days)?
            };
            if page.is_empty() {
                cursor = 0;
                complete = true;
                stop = "lap_complete";
                break;
            }
            for session in page {
                if Instant::now() >= deadline {
                    break 'lap;
                }
                let previous_cursor = cursor;
                cursor = session.id;
                // A row superseded at its path by the same row as last time:
                // no filesystem call, no judgement (0.8.123 re-judged 105 of
                // 112 every run). A new superseder, or none, judges again.
                let superseder = self
                    .store_ref()
                    .sessions_at_worktree_path(&session.worktree_path)
                    .ok()
                    .and_then(|rows| super::super::strip::superseder_of(&session, &rows));
                if superseder.is_some() && superseded.get(&session.id) == superseder.as_ref() {
                    crate::phase_telemetry::add(
                        "checkout_retirement_superseded_remembered",
                        std::time::Duration::ZERO,
                    );
                    continue;
                }
                // Existence from one listing per pool directory (entry
                // types, no call per row); a pool that cannot be listed is
                // asked per folder.
                let exists = match listing.exists(&session.worktree_path, deadline) {
                    Some(exists) => exists,
                    None => Path::new(&session.worktree_path).exists(),
                };
                if cleaned && !exists {
                    // The usual cleaned session: nothing left on disk.
                    continue;
                }
                // A retired checkout's tombstone is no checkout: for a
                // session still recorded as closed (its cleaned record was
                // lost) it reads as gone, so the reconciliation below runs.
                let tombstone = exists
                    && super::super::tombstone::is_checkout_tombstone(Path::new(
                        &session.worktree_path,
                    ));
                let exists = exists && (cleaned || !tombstone);
                // For a cleaned session it is neither a checkout nor
                // garbage: skipped, and removed once it has expired (its
                // archive is gone, or it never had one and is older than
                // `recovery_archive_days`).
                if tombstone && cleaned {
                    crate::phase_telemetry::add(
                        "checkout_retirement_tombstone_skipped",
                        std::time::Duration::ZERO,
                    );
                    let tombstone_path = Path::new(&session.worktree_path);
                    if (self.tombstone_expired(tombstone_path)
                        || self.tombstone_past_max_age(session.id, tombstone_path))
                        && super::super::tombstone::remove_checkout_tombstone(Path::new(
                            &session.worktree_path,
                        ))
                    {
                        crate::phase_telemetry::add(
                            "checkout_retirement_tombstone_expired",
                            std::time::Duration::ZERO,
                        );
                    }
                    continue;
                }
                if !exists {
                    // Moved into the trash but the cleaned record was
                    // lost: record it now. Any other missing checkout
                    // is the missing-checkout lane's, which proves the
                    // absence first.
                    if self.checkout_proven_trashed(session.id)
                        && self.record_trashed_session_cleaned(session.id)
                    {
                        report.reconciled_trashed += 1;
                        crate::phase_telemetry::add(
                            "checkout_retirement_reconciled_trashed",
                            std::time::Duration::ZERO,
                        );
                    }
                    continue;
                }
                let adopted = session.origin == crate::SessionOrigin::Adopted;
                if adopted
                    && !Self::adopted_close_is_old(&session, adopted_days, crate::clock::epoch_ms())
                {
                    report.adopted.waiting += 1;
                    continue;
                }
                if self.remembered_keep_holds(&session, crate::clock::epoch_ms()) {
                    report.adopted.remembered += usize::from(adopted);
                    report.keep_memo_skips += 1;
                    crate::phase_telemetry::add(
                        "checkout_retirement_keep_memo_skips",
                        std::time::Duration::ZERO,
                    );
                    continue;
                }
                report.examined += 1;
                if !cleaned {
                    report.closed_examined += 1;
                }
                let outcome = self.retire_closed_checkout(session.id, run)?;
                if adopted {
                    report.adopted.examined += 1;
                    if let RetireOutcome::Kept(code) = outcome {
                        *report.adopted.kept_by_reason.entry(code).or_default() += 1;
                    } else {
                        report.adopted.retired += 1;
                        crate::phase_telemetry::add(
                            "checkout_retirement_adopted_retired",
                            std::time::Duration::ZERO,
                        );
                    }
                }
                if cleaned && outcome.retired() {
                    report.retired_cleaned_leftovers += 1;
                    crate::phase_telemetry::add(
                        "checkout_retirement_cleaned_leftover_retired",
                        std::time::Duration::ZERO,
                    );
                }
                match outcome {
                    RetireOutcome::RetiredClean => report.retired_clean += 1,
                    RetireOutcome::RetiredForced => report.retired_forced += 1,
                    RetireOutcome::Kept(code)
                        if code == "process_use_unknown"
                            || code == "volume_turn_unavailable"
                            || code == "volume_turn_error"
                            || code == "sandboxed_context" =>
                    {
                        // Not a verdict about this checkout: the run
                        // could not look, or never had its volume's turn.
                        // The next run, due soon, starts with it. (A missing
                        // volume turn is never passed over: passing over it
                        // would pass over every checkout after it too.)
                        *report.kept.entry(code.to_string()).or_default() += 1;
                        report.process_use_unavailable |= code == "process_use_unknown";
                        cursor = previous_cursor;
                        stop = code;
                        break 'lap;
                    }
                    RetireOutcome::Kept(code) => {
                        *report.kept.entry(code.to_string()).or_default() += 1;
                        if code == "leftover_superseded"
                            && let Some(superseder) = superseder
                        {
                            newly_superseded.insert(session.id, superseder);
                        }
                    }
                }
            }
        }
        if !newly_superseded.is_empty() {
            crate::warn_unrecorded(
                "remember superseded checkouts",
                self.update_meta_json(
                    CHECKOUT_RETIREMENT_SUPERSEDED_KEY,
                    |stored: &mut std::collections::BTreeMap<i64, i64>| {
                        stored.extend(newly_superseded.iter().map(|(id, by)| (*id, *by)));
                        while stored.len() > RETIRE_SUPERSEDED_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if !cleaned {
            report.closed_stop = stop;
            crate::phase_telemetry::add(
                match stop {
                    "lap_complete" => "checkout_retirement_closed_lap_stop_lap_complete",
                    "process_use_unknown" => {
                        "checkout_retirement_closed_lap_stop_process_use_unknown"
                    }
                    "volume_turn_unavailable" => {
                        "checkout_retirement_closed_lap_stop_volume_turn_unavailable"
                    }
                    "volume_turn_error" => "checkout_retirement_closed_lap_stop_volume_turn_error",
                    _ => "checkout_retirement_closed_lap_stop_deadline",
                },
                std::time::Duration::ZERO,
            );
        }
        crate::warn_unrecorded(
            "advance the checkout retirement cursor",
            self.store_ref().meta_set(cursor_key, &cursor.to_string()),
        );
        Ok(complete)
    }
}
