//! The pass that strips closed checkouts.

use super::*;

impl Broker {
    /// Strip catalogued regenerable directories from closed checkouts, with
    /// the evidence of `run` (open sessions' paths resolved once, one
    /// open-file observation), at most `cap` checkouts, until `deadline`.
    /// Starts from the folders that exist (one listing per pool directory),
    /// each judged once through the row that owns it ([`judges_before`]),
    /// oldest close first; the backlog is counted only afterwards, within
    /// its own small budget. Never waits for a lock: a checkout whose
    /// lifecycle claim is busy is left for the next pass. Every outcome is
    /// counted by reason in the command's phase counters.
    pub(crate) fn strip_closed_checkouts(
        &self,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
        cap: usize,
    ) -> CheckoutStripReport {
        let _span = crate::phase_telemetry::span("checkout_strip_pass");
        let mut report = CheckoutStripReport::default();
        // Each candidate needs its recorded holder's liveness, and a
        // sandboxed process cannot list processes: on the busiest repository
        // such passes refused every candidate as `holder_unknown` (1,980
        // refusals and 1,542 s in a day, nothing stripped). Leave it to an
        // unsandboxed pass; the last observed backlog carries over.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            return report;
        }
        let deadline = deadline.min(run.deadline());
        let rows = match self
            .store_ref()
            .closed_spawned_sessions_oldest_closed_first(STRIP_CANDIDATES_MAX)
        {
            Ok(sessions) => sessions,
            Err(error) => {
                crate::warn_unrecorded::<(), _>("list closed checkouts to strip", Err(error));
                return report;
            }
        };
        let live = self.store_ref().live_sessions().unwrap_or_default();
        let open_paths = live
            .iter()
            .filter(|session| session.cleanup_state == crate::SessionCleanupState::Open)
            .map(|session| session.worktree_path.clone())
            .collect::<BTreeSet<_>>();
        // One judge per recorded path, from the records alone (no
        // filesystem call), oldest close first, resumed from where the last
        // pass stopped.
        let mut by_path: BTreeMap<&str, &Session> = BTreeMap::new();
        for row in &rows {
            let path = row.worktree_path.as_str();
            if open_paths.contains(path) {
                continue;
            }
            match by_path.get_mut(path) {
                Some(current) => {
                    if judges_before(row, current) {
                        *current = row;
                    }
                }
                None => {
                    by_path.insert(path, row);
                }
            }
        }
        let mut judges = by_path.into_values().collect::<Vec<_>>();
        judges.sort_by_key(|session| judge_key(session));
        let cursor: Option<(i64, i64)> = self.meta_json(CHECKOUT_STRIP_CURSOR_KEY);
        let start = cursor.map_or(0, |cursor| {
            judges.partition_point(|session| judge_key(session) <= cursor)
        });
        judges.rotate_left(start);
        let mut listing = PoolListing::default();
        let listing_deadline = (Instant::now() + POOL_LISTING_BUDGET).min(deadline);
        let mut next_cursor = cursor;
        let mut lap_complete = true;
        let effective = crate::auto_cleanup::effective_venv_markers_checked(self.main_root());
        let venv_markers = effective.names;
        let markers_changed = crate::auto_cleanup::venv_markers_gained(
            &self.meta_json::<Vec<String>>(CHECKOUT_STRIP_MARKERS_KEY),
            &venv_markers,
        );
        let done: BTreeMap<i64, i64> = if markers_changed {
            crate::phase_telemetry::add("checkout_strip_memo_markers_changed", Duration::ZERO);
            BTreeMap::new()
        } else {
            self.meta_json(CHECKOUT_STRIP_DONE_KEY)
        };
        let backoff: BTreeMap<i64, StripBackoff> = self.meta_json(CHECKOUT_STRIP_BACKOFF_KEY);
        let mut newly_done = BTreeMap::new();
        let absent: BTreeMap<i64, i64> = self.meta_json(CHECKOUT_STRIP_ABSENT_KEY);
        let mut newly_absent = BTreeMap::new();
        let mut absent_seen_again = BTreeSet::new();
        let mut backoff_updates: BTreeMap<i64, Option<StripBackoff>> = BTreeMap::new();
        let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
        for session in judges {
            let closed_at = session.closed_at.unwrap_or(0);
            if report.checkouts_listed >= cap || Instant::now() >= deadline {
                report.more_remaining = true;
                lap_complete = false;
                crate::phase_telemetry::add(
                    if report.checkouts_listed >= cap {
                        "checkout_strip_stopped_cap"
                    } else {
                        "checkout_strip_stopped_deadline"
                    },
                    Duration::ZERO,
                );
                break;
            }
            next_cursor = Some(judge_key(session));
            if done.get(&session.id) == Some(&closed_at) {
                report.skipped_remembered += 1;
                crate::phase_telemetry::add("checkout_strip_skipped_remembered", Duration::ZERO);
                continue;
            }
            // Backed off after transient keeps: not looked at, and not
            // counted toward the cap, so it never starves newer checkouts.
            let previous = backoff
                .get(&session.id)
                .filter(|entry| entry.closed_at == closed_at);
            if previous.is_some_and(|entry| entry.until_ms > crate::clock::epoch_ms()) {
                report.skipped_backoff += 1;
                crate::phase_telemetry::add("checkout_strip_skipped_backoff", Duration::ZERO);
                continue;
            }
            // The folder's existence, just before judging: from its pool
            // directory's listing (one listing per pool, entry types only),
            // else checked by `strip_one_checkout` itself.
            let listing_started = Instant::now();
            let exists = listing.exists(&session.worktree_path, listing_deadline);
            report.folder_listing_ms = report
                .folder_listing_ms
                .saturating_add(elapsed_ms(listing_started));
            if exists == Some(false) {
                report.folders_missing += 1;
                continue;
            }
            // Proven absent by an earlier pass: skipped while the listing
            // cannot say otherwise; seen again in its pool's listing, it is
            // judged again and the memory dropped.
            if absent.get(&session.id) == Some(&closed_at) {
                if exists == Some(true) {
                    absent_seen_again.insert(session.id);
                    crate::phase_telemetry::add("checkout_strip_absent_seen_again", Duration::ZERO);
                } else {
                    report.folders_missing += 1;
                    continue;
                }
            }
            report.folders_found += 1;
            report.checkouts_examined += 1;
            crate::phase_telemetry::add("checkout_strip_examined", Duration::ZERO);
            let transient_before = transient_refusals(&report);
            let checkout_deadline = deadline.min(Instant::now() + STRIP_CHECKOUT_BUDGET);
            match self.strip_one_checkout(
                session,
                run,
                &mut holders,
                checkout_deadline,
                StripContext {
                    venv_markers: &venv_markers,
                    finishing_caller: None,
                },
                &mut report,
            ) {
                CheckoutStrip::Done(directories) => {
                    if directories > 0 {
                        report.checkouts_stripped += 1;
                        report.directories_stripped += directories;
                        crate::phase_telemetry::add(
                            "checkout_strip_stripped_checkout",
                            Duration::ZERO,
                        );
                    }
                    // A directory kept only because a probe failed, time ran
                    // out or a rename failed is asked again, after a backoff
                    // that doubles per failure; a clean outcome resets it.
                    if transient_refusals(&report) == transient_before {
                        newly_done.insert(session.id, closed_at);
                        if backoff.contains_key(&session.id) {
                            backoff_updates.insert(session.id, None);
                            crate::phase_telemetry::add(
                                "checkout_strip_backoff_cleared",
                                Duration::ZERO,
                            );
                        }
                    } else {
                        let failures = previous.map_or(0, |entry| entry.failures) + 1;
                        backoff_updates.insert(
                            session.id,
                            Some(StripBackoff {
                                closed_at,
                                failures,
                                until_ms: crate::clock::epoch_ms()
                                    .saturating_add(strip_backoff_delay_ms(failures)),
                            }),
                        );
                        report.backoff_set += 1;
                        crate::phase_telemetry::add("checkout_strip_backoff_set", Duration::ZERO);
                    }
                }
                CheckoutStrip::Refused(code) => {
                    note_refusal(&mut report, code);
                    // A retired checkout's tombstone is no checkout folder.
                    if code == "tombstone" {
                        report.folders_found = report.folders_found.saturating_sub(1);
                    }
                    // Ownership never changes for a session: not asked again.
                    if code == "adopted" || code == "not_owned" || code == "tombstone" {
                        newly_done.insert(session.id, closed_at);
                    }
                    // A folder proven absent (ENOENT) while its pool
                    // directory exists and lists (so an unmounted or
                    // unreachable volume is never remembered as absent) is
                    // not stat-ed again for this close, so the time goes to
                    // folders that exist (0.8.123: 688 of 900 examined were
                    // absent).
                    if code == "checkout_missing"
                        && Path::new(&session.worktree_path)
                            .parent()
                            .is_some_and(|pool| std::fs::read_dir(pool).is_ok())
                    {
                        newly_absent.insert(session.id, closed_at);
                    }
                    if code == "process_use_unknown" {
                        report.process_use_unavailable = true;
                        report.more_remaining = true;
                        break;
                    }
                    if code == "deadline" && Instant::now() >= deadline {
                        report.more_remaining = true;
                        lap_complete = false;
                        break;
                    }
                }
            }
        }
        if !newly_done.is_empty() {
            crate::warn_unrecorded(
                "remember stripped checkouts",
                self.update_meta_json(
                    CHECKOUT_STRIP_DONE_KEY,
                    |stored: &mut BTreeMap<i64, i64>| {
                        if markers_changed {
                            stored.clear();
                        }
                        stored.extend(newly_done.iter().map(|(id, at)| (*id, *at)));
                        while stored.len() > STRIP_DONE_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
            // Never after a failed tip read: the set is then incomplete.
            if markers_changed && effective.tip_read {
                crate::warn_unrecorded(
                    "record the venv markers the strip memo was written under",
                    self.update_meta_json(
                        CHECKOUT_STRIP_MARKERS_KEY,
                        |stored: &mut Vec<String>| {
                            *stored = crate::auto_cleanup::venv_markers_record(&venv_markers);
                        },
                    ),
                );
            }
        }
        if !newly_absent.is_empty() || !absent_seen_again.is_empty() {
            crate::warn_unrecorded(
                "remember absent checkout folders",
                self.update_meta_json(
                    CHECKOUT_STRIP_ABSENT_KEY,
                    |stored: &mut BTreeMap<i64, i64>| {
                        for id in &absent_seen_again {
                            stored.remove(id);
                        }
                        stored.extend(newly_absent.iter().map(|(id, at)| (*id, *at)));
                        while stored.len() > STRIP_DONE_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        if report.folders_missing > 0 {
            crate::phase_telemetry::add("checkout_strip_folders_missing", Duration::ZERO);
        }
        // A lap that reached its end starts from the oldest close again.
        let next_cursor = if lap_complete { None } else { next_cursor };
        if next_cursor != cursor {
            crate::warn_unrecorded(
                "remember where the strip pass stopped",
                self.update_meta_json(
                    CHECKOUT_STRIP_CURSOR_KEY,
                    |stored: &mut Option<(i64, i64)>| {
                        *stored = next_cursor;
                    },
                ),
            );
        }
        if !backoff_updates.is_empty() {
            crate::warn_unrecorded(
                "remember strip retry backoffs",
                self.update_meta_json(
                    CHECKOUT_STRIP_BACKOFF_KEY,
                    |stored: &mut BTreeMap<i64, StripBackoff>| {
                        for (id, update) in &backoff_updates {
                            match update {
                                Some(entry) => {
                                    stored.insert(*id, *entry);
                                }
                                None => {
                                    stored.remove(id);
                                }
                            }
                        }
                        while stored.len() > STRIP_BACKOFF_ENTRIES_MAX {
                            let Some((&earliest, _)) =
                                stored.iter().min_by_key(|(_, entry)| entry.until_ms)
                            else {
                                break;
                            };
                            stored.remove(&earliest);
                        }
                    },
                ),
            );
        }
        if report.directories_stripped > 0 {
            crate::phase_telemetry::add("checkout_strip_checkouts_stripped", Duration::ZERO);
        }
        // Counted after the strip, so counting never spends its budget, and
        // the per-folder part only once enough checkouts were judged.
        let backlog_deadline = Instant::now() + BACKLOG_BUDGET;
        let count_regenerable =
            report.checkouts_examined >= STRIP_MIN_JUDGED_BEFORE_ACCOUNTING || lap_complete;
        report.backlog = self.observe_checkout_backlog(
            &mut listing,
            &live,
            &rows,
            &open_paths,
            backlog_deadline,
            count_regenerable,
        );
        crate::phase_telemetry::attach(
            "checkout_strip",
            serde_json::json!({
                "folders_found": report.folders_found,
                "skipped_remembered": report.skipped_remembered,
                "folders_missing": report.folders_missing,
                "lap_complete": lap_complete,
                "skipped_backoff": report.skipped_backoff,
                "backoff_set": report.backoff_set,
                "venv_unexpected": report.venv_unexpected,
                "checkouts_examined": report.checkouts_examined,
                "checkouts_listed": report.checkouts_listed,
                "candidates_found": report.candidates_found,
                "checkouts_stripped": report.checkouts_stripped,
                "directories_stripped": report.directories_stripped,
                "refused": report.refused,
                "move_failed_causes": report.move_failed_causes,
                "more_remaining": report.more_remaining,
                "phase_ms": {
                    "folder_listing": report.folder_listing_ms,
                    "discover": report.discover_ms,
                    "prove": report.prove_ms,
                    "move": report.move_ms,
                },
                "backlog": report.backlog,
            }),
        );
        report
    }
}
