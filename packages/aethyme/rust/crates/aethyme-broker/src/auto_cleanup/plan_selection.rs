//! Selecting the candidates of one pass.

use super::*;

impl Broker {
    /// The closed-checkout planner. With `cheap_keeps`, a group the database
    /// decides ([`fast_judging::database_keep`]) or the keep memo still
    /// proves kept ([`fast_judging::keep_memo_entry_holds`]) is kept before
    /// `inspect_group` and the verdict run, and costs none of the pass's
    /// judged shares. Full judgments alternate between the priority lane and
    /// the lap, priority first.
    pub(super) fn auto_cleanup_plan_with_group_inspector_limited<F>(
        &mut self,
        deadline: Option<Instant>,
        max_selected: usize,
        selection: RemovalSelection,
        cheap_keeps: bool,
        mut inspect_group: F,
    ) -> Result<AutoCleanupPlan, BrokerOpError>
    where
        F: FnMut(
            &mut Self,
            &AutoCleanupCheckoutGroup,
            &[Session],
            &[ResolvedWorktreePath],
            Option<Instant>,
        ) -> Result<AutoCleanupGroupInspection, BrokerOpError>,
    {
        let mut report = AutoCleanupReport {
            evaluated_at_ms: now_ms(),
            ..AutoCleanupReport::default()
        };
        let policy = match AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) => policy,
            Err(error) => {
                report.config_error = Some(error);
                return Ok(AutoCleanupPlan::nothing(report));
            }
        };
        report.enabled = policy.auto_remove;
        if !policy.auto_remove {
            return Ok(AutoCleanupPlan::nothing(report));
        }
        let retention = match crate::load_retention_policy(self.main_root()) {
            Ok(policy) => policy,
            Err(error) => {
                report.config_error = Some(format!("retention policy unreadable: {error}"));
                return Ok(AutoCleanupPlan::nothing(report));
            }
        };
        let cleanup_grace_hours = retention.closed_worktree_grace_hours;
        // Check timings an earlier caller left on this thread are not this
        // pass's.
        let _ = fast_judging::take_check_timings();
        let (mut cursor, mut expected_cursor) = self.auto_cleanup_cursor()?;
        let memo_raw = self.store().meta_get(KEEP_MEMO_KEY)?;
        let mut memo = decode_keep_memo(memo_raw.as_deref());
        let memo_policy = keep_memo_policy(&policy);
        let mut memo_changed = false;
        let mut upstream_checked = false;
        let mut upstream: Option<(String, String)> = None;
        let mut selected = Vec::new();
        let mut lease_process_table = LeaseProcessTableSnapshot::default();
        let mut gate_witnesses = GateWitnessSnapshot::default();
        let mut alias_refresh_generation = None;
        let mut examined = 0_usize;
        let mut memo_skips = 0_usize;
        let mut memo_hits = AutoCleanupMemoHits::default();
        let mut db_in_grace = 0_usize;
        let mut db_session_open = 0_usize;
        let mut priority_db_skips = 0_usize;
        let mut priority_examined = 0_usize;
        let mut priority_selected = 0_usize;
        // Full judgments per lane in this pass, which each lane's share
        // counts; database and memo keeps cost none.
        let mut priority_judged = 0_usize;
        let mut lap_judged = 0_usize;
        let mut priority_memo =
            PriorityMemo::decode(self.store().meta_get(PRIORITY_MEMO_KEY)?.as_deref());
        let mut priority_memo_changed = false;
        let mut priority_memo_skips = 0_usize;
        // Groups the priority lane judged in this pass, skipped by every lap
        // page of the same pass.
        let mut priority_paths = std::collections::BTreeSet::<PathBuf>::new();
        // Under capacity pressure a bounded pass keeps going page by page
        // while time remains; otherwise each pass keeps its one-page tranche
        // and the background worker paces the lap. The worker's steady
        // removal (no pressure) runs the priority lane and a short stretch of
        // the lap without probing.
        let probe_started = Instant::now();
        let (priority_lane, multi_page, lap_limit) = match selection {
            RemovalSelection::Probe => {
                let pressure = deadline.is_some() && self.checkout_capacity_pressure(deadline);
                (pressure, pressure, None)
            }
            RemovalSelection::Steady => (true, false, Some(STEADY_LAP_GROUPS_PER_PASS)),
        };
        let probe_elapsed = probe_started.elapsed();
        if selection == RemovalSelection::Probe {
            crate::phase_telemetry::add("auto_cleanup_capacity_probe", probe_elapsed);
        }
        let mut first_page = true;
        let mut scan_elapsed = Duration::ZERO;
        loop {
            let cursor_before_scan = cursor;
            let scan_started = Instant::now();
            let mut waiting_on = None;
            let scan = self.auto_cleanup_checkout_groups(&mut cursor, deadline, &mut waiting_on)?;
            scan_elapsed += scan_started.elapsed();
            let Some(scan) = scan else {
                if first_page {
                    report.deferred += 1;
                    crate::phase_telemetry::add("auto_cleanup_removal_scan", scan_elapsed);
                    crate::phase_telemetry::add(
                        "auto_cleanup_removal_inventory_unavailable",
                        Duration::ZERO,
                    );
                    report.lanes = Some(AutoCleanupLanes {
                        removal_scan_ms: duration_ms(Some(scan_elapsed)),
                        removal_inventory_unavailable: true,
                        removal_probe_ms: duration_ms(Some(probe_elapsed)),
                        // Time the probe used up before the scan could start
                        // is what the scan was really waiting on.
                        removal_inventory_wait: Some(
                            if deadline_expired_at(deadline, scan_started) {
                                InventoryWait::CapacityProbe
                            } else {
                                waiting_on.unwrap_or(InventoryWait::CohortIndex)
                            },
                        ),
                        ..AutoCleanupLanes::default()
                    });
                    return Ok(AutoCleanupPlan::nothing(report));
                }
                break;
            };
            if scan.unresolved_rows > 0 {
                report.kept.push(AutoKeptCheckout {
                    worktree: "<session checkout inventory>".into(),
                    sessions: Vec::new(),
                    reason: format!(
                        "{} session checkout path(s) could not be resolved; cleanup remains blocked",
                        scan.unresolved_rows
                    ),
                    ..Default::default()
                });
                return Ok(AutoCleanupPlan::nothing(report));
            }
            if cursor != cursor_before_scan {
                self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
            }
            // Older installed routers do not write the close outbox atomically.
            // Reconcile only this rotating, bounded cohort page so a closure made
            // by one of those clients eventually receives its original grace
            // without turning routine maintenance into a full-history query.
            let legacy_closed_spawned_ids = scan
                .groups
                .iter()
                .filter(|group| !policy.is_pinned(&group.worktree))
                .flat_map(|group| group.sessions.iter())
                .filter(|session| {
                    session.origin == SessionOrigin::Spawned
                        && session.status.is_closed()
                        && session.cleanup_state == SessionCleanupState::Closed
                })
                .map(|session| session.id)
                .collect::<Vec<_>>();
            self.store().request_closed_spawned_checkout_cleanups(
                &legacy_closed_spawned_ids,
                cleanup_grace_hours,
                now_ms(),
            )?;
            if alias_refresh_generation
                .is_some_and(|generation| generation != scan.alias_refresh_generation)
            {
                // The path index moved under this pass; the next pass starts a
                // fresh selection against the new lap.
                break;
            }
            alias_refresh_generation = Some(scan.alias_refresh_generation);
            let AutoCleanupGroupScan {
                groups: lap_groups,
                live,
                live_worktrees,
                ..
            } = scan;

            // Under capacity pressure, and in the worker's steady removal,
            // judge what most likely became removable first: a merged pull
            // request, then a due cleanup request. The lap still visits
            // every group in session order, so nothing is starved.
            let mut priority_queue = std::collections::VecDeque::new();
            if first_page && priority_lane {
                let _span = crate::phase_telemetry::span("auto_cleanup_priority_selection");
                let (groups, skips) = self.auto_cleanup_priority_groups(
                    &priority_memo,
                    now_ms(),
                    cleanup_grace_hours,
                    deadline,
                )?;
                priority_memo_skips += skips;
                for _ in 0..skips.min(4096) {
                    crate::phase_telemetry::add("auto_cleanup_priority_memo_skip", Duration::ZERO);
                }
                for (group, merged) in groups {
                    // A group the database keeps (inside its grace, or an
                    // open session uses it) is no priority: the lap reports
                    // it, and its cleanup request wakes removal once its
                    // grace ends.
                    if cheap_keeps
                        && timed(CheckKind::Database, || {
                            fast_judging::database_keep(
                                &group,
                                &live,
                                &live_worktrees,
                                &retention,
                                now_ms(),
                            )
                        })
                        .is_some()
                    {
                        priority_db_skips += 1;
                        crate::phase_telemetry::add(
                            "auto_cleanup_priority_db_skip",
                            Duration::ZERO,
                        );
                        continue;
                    }
                    priority_queue.push_back((group, merged));
                }
            }
            let mut lap_queue = std::collections::VecDeque::from(lap_groups);
            let mut stop_pass = false;
            // Full judgments alternate between the lanes, priority first, so
            // the lap gets every other one and moves on every pass however
            // many priority candidates there are.
            let mut lap_turn = false;
            // The lap's share is spent and its next group needs a full
            // judgment.
            let mut lap_closed = false;
            loop {
                if deadline_expired(deadline) {
                    stop_pass = true;
                    break;
                }
                let priority_open =
                    priority_judged < PRIORITY_GROUPS_PER_PASS && !priority_queue.is_empty();
                let lap_open = !lap_closed && !lap_queue.is_empty();
                let take_lap = match (priority_open, lap_open) {
                    (false, false) => break,
                    (true, true) => lap_turn,
                    (_, lap_open) => lap_open,
                };
                let (priority, group) = if take_lap {
                    let Some(group) = lap_queue.pop_front() else {
                        break;
                    };
                    (None, group)
                } else {
                    let Some((group, merged)) = priority_queue.pop_front() else {
                        break;
                    };
                    (Some(merged), group)
                };
                let cursor_session_id = checkout_group_cursor_session_id(&group);
                if priority.is_none() && priority_paths.contains(&group.worktree) {
                    // Already judged by the priority lane in this pass.
                    cursor.after_session_id = cursor_session_id;
                    self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
                    continue;
                }
                if priority.is_some() {
                    priority_paths.insert(group.worktree.clone());
                }
                // A lap group still queued for the priority lane is judged
                // here, once, and remembered as the priority lane would.
                let queued_merged = if priority.is_none() {
                    priority_queue
                        .iter()
                        .position(|(queued, _)| queued.worktree == group.worktree)
                        .and_then(|index| priority_queue.remove(index))
                        .map(|(_, merged)| merged)
                } else {
                    None
                };
                let worktree_key = group.worktree.to_string_lossy().into_owned();
                if cheap_keeps {
                    // Decided by the database alone: no Git process, no walk.
                    if let Some(kept) = timed(CheckKind::Database, || {
                        fast_judging::database_keep(
                            &group,
                            &live,
                            &live_worktrees,
                            &retention,
                            now_ms(),
                        )
                    }) {
                        if kept.code == "in_grace" {
                            db_in_grace += 1;
                            crate::phase_telemetry::add(
                                "auto_cleanup_db_kept_in_grace",
                                Duration::ZERO,
                            );
                        } else {
                            db_session_open += 1;
                            crate::phase_telemetry::add(
                                "auto_cleanup_db_kept_session_open",
                                Duration::ZERO,
                            );
                        }
                        report.kept.push(kept);
                        if priority.is_none() {
                            cursor.after_session_id = cursor_session_id;
                            self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
                        }
                        continue;
                    }
                    // A closed checkout the retirement lane owns (kept on
                    // purpose, remembered, or already in its trash): removal
                    // refuses it at its last step anyway, so its proof is
                    // not run again here. On the busiest repository the
                    // removal lane's 70 status proofs in 23 runs took 16.1 s
                    // each and selected nothing.
                    if group
                        .sessions
                        .iter()
                        .any(|session| self.checkout_retirement_owns(session.id))
                    {
                        crate::phase_telemetry::add(
                            "auto_cleanup_skipped_retirement_lane_owns",
                            Duration::ZERO,
                        );
                        report.kept.push(AutoKeptCheckout {
                            worktree: group.worktree.to_string_lossy().into_owned(),
                            sessions: group.sessions.iter().map(|session| session.id).collect(),
                            reason: "the checkout retirement lane owns this closed checkout (kept on purpose or in its trash)".into(),
                            code: "retirement_lane_owns".into(),
                            ..Default::default()
                        });
                        if priority.is_none() {
                            cursor.after_session_id = cursor_session_id;
                            self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
                        }
                        continue;
                    }
                    // Remembered: kept for a reason only a change lifts, and
                    // nothing it depended on changed.
                    if !upstream_checked
                        && memo
                            .entries
                            .get(&worktree_key)
                            .is_some_and(|entry| entry.code == fast_judging::MEMO_NOT_CONTAINED)
                    {
                        upstream_checked = true;
                        upstream = timed(CheckKind::Upstream, || {
                            let _git_deadline = deadline.map(crate::git::limit_git_until);
                            self.remote_default_ref_and_tip()
                        });
                    }
                    let session_ids = group
                        .sessions
                        .iter()
                        .map(|session| session.id)
                        .collect::<Vec<_>>();
                    let remembered = timed(CheckKind::Memo, || {
                        memo.entries
                            .get(&worktree_key)
                            .filter(|entry| {
                                fast_judging::keep_memo_entry_holds(
                                    entry,
                                    &fast_judging::MemoContext {
                                        worktree: &group.worktree,
                                        session_ids: &session_ids,
                                        policy: &memo_policy,
                                        upstream_tip: upstream
                                            .as_ref()
                                            .map(|(_, tip)| tip.as_str()),
                                        removal_attempt_recorded: entry.code
                                            == fast_judging::MEMO_UNMARKED_DELETIONS
                                            && self.removal_attempt_any(&group.worktree),
                                        now_ms: now_ms(),
                                    },
                                )
                            })
                            .map(|entry| fast_judging::remembered_kept(&worktree_key, entry))
                    });
                    if remembered.is_none() {
                        // Why this group is judged in full again: never kept
                        // (or forgotten), or a remembered verdict that no
                        // longer holds because something it depended on
                        // changed. Read together with the status checks
                        // that follow, these say which full judgments repeat
                        // a verdict.
                        crate::phase_telemetry::add(
                            if memo.entries.contains_key(&worktree_key) {
                                "auto_cleanup_memo_miss_changed"
                            } else {
                                "auto_cleanup_memo_miss_absent"
                            },
                            Duration::ZERO,
                        );
                    }
                    if let Some(kept) = remembered {
                        // Nothing the verdict depended on changed: keep it
                        // without judging it again.
                        memo_skips += 1;
                        memo_hits.count(&kept.code);
                        examined += 1;
                        report.kept.push(kept);
                        if priority.is_some() || queued_merged.is_some() {
                            priority_examined += 1;
                            crate::phase_telemetry::add(
                                "auto_cleanup_priority_examined",
                                Duration::ZERO,
                            );
                        }
                        // As after a full judgment: the lap moves past every
                        // group it reached, a queued priority one included
                        // (otherwise the lap's last group needs a pass more).
                        if priority.is_none() {
                            cursor.after_session_id = cursor_session_id;
                            self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
                        }
                        if let Some(merged) = priority.or(queued_merged) {
                            priority_memo.remember_with(
                                worktree_key,
                                merged,
                                PriorityOutcome::Kept,
                                None,
                                now_ms(),
                            );
                            priority_memo_changed = true;
                        }
                        continue;
                    }
                }
                if priority.is_none() && lap_limit.is_some_and(|limit| lap_judged >= limit) {
                    // The steady lap's share of this pass is spent; the cursor
                    // stays on the last group it passed, and a queued priority
                    // group goes back to the priority lane.
                    if let Some(merged) = queued_merged {
                        priority_queue.push_front((group.clone(), merged));
                    }
                    lap_queue.push_front(group);
                    lap_closed = true;
                    continue;
                }
                examined += 1;
                if priority.is_none() {
                    lap_judged += 1;
                } else {
                    priority_judged += 1;
                }
                // The other lane judges next.
                lap_turn = priority.is_some();
                // What the checkout's files said before the judgment: a keep
                // is remembered only if they still say it after.
                let signal_before = if cheap_keeps {
                    fast_judging::checkout_signal(&group.worktree)
                } else {
                    None
                };
                let judged_from_ms = now_ms();
                let deferred_before = report.deferred;
                let selected_before = selected.len();
                let kept_before = report.kept.len();
                let inspection = timed(CheckKind::Inspect, || {
                    inspect_group(self, &group, &live, &live_worktrees, deadline)
                })?;
                let mut stop_for_deadline = false;
                let inspection = if deadline_expired(deadline) {
                    stop_for_deadline = true;
                    AutoCleanupGroupInspection::Deferred
                } else {
                    inspection
                };
                match inspection {
                    AutoCleanupGroupInspection::Candidate(candidate) => {
                        let candidate = *candidate;
                        if !upstream_checked {
                            upstream_checked = true;
                            upstream = timed(CheckKind::Upstream, || {
                                let _git_deadline = deadline.map(crate::git::limit_git_until);
                                self.remote_default_ref_and_tip()
                            });
                        }
                        if deadline_expired(deadline) {
                            report.deferred += 1;
                            stop_for_deadline = true;
                        } else if let Some(upstream) = upstream.as_ref() {
                            // One deep verdict: ancestry first, then the
                            // landing search while time remains. (A shallow
                            // verdict that deferred to a deep one ran every
                            // other proof twice.) Selection reuses the pass's
                            // open-session index; apply re-reads it.
                            let verdict = self.auto_cleanup_verdict(
                                &candidate,
                                &policy,
                                upstream,
                                AutoCleanupVerdictOptions {
                                    deep: true,
                                    deadline,
                                    selected: None,
                                    lease_process_table: &mut lease_process_table,
                                    gate_witnesses: &mut gate_witnesses,
                                    live_index: Some((live.as_slice(), live_worktrees.as_slice())),
                                },
                            );
                            if deadline_expired(deadline) {
                                report.deferred += 1;
                                stop_for_deadline = true;
                            } else {
                                match verdict {
                                    Ok(proof) => {
                                        memo_changed |=
                                            memo.entries.remove(&worktree_key).is_some();
                                        selected.push((candidate, proof));
                                    }
                                    Err(NotRemoved::Defer) => report.deferred += 1,
                                    Err(NotRemoved::Keep(reason)) => {
                                        let code = kept_reason_code(&reason);
                                        let candidate_ids = candidate.session_ids();
                                        let mut ignored_blockers = Vec::new();
                                        if code == "ignored_content" {
                                            // The verdict stops at the first
                                            // blocker; list them all once so the
                                            // report can say what to configure.
                                            if let Ok(blockers) =
                                                timed(CheckKind::BlockerListing, || {
                                                    ignored_content_blockers(
                                                        &candidate.worktree,
                                                        &policy,
                                                        IGNORED_BLOCKER_LIMIT,
                                                    )
                                                })
                                            {
                                                ignored_blockers = blockers
                                                    .into_iter()
                                                    .map(|(relative, _)| relative)
                                                    .collect();
                                            }
                                            if !ignored_blockers.is_empty()
                                                && let Some(head) =
                                                    fast_judging::checkout_head_from_files(
                                                        &candidate.worktree,
                                                    )
                                            {
                                                memo.entries.insert(
                                                    worktree_key.clone(),
                                                    KeepMemoEntry {
                                                        head,
                                                        policy: memo_policy.clone(),
                                                        fingerprint: keep_memo_fingerprint(
                                                            &candidate.worktree,
                                                            &ignored_blockers,
                                                        ),
                                                        blockers: ignored_blockers.clone(),
                                                        sessions: candidate_ids.clone(),
                                                        reason: reason.clone(),
                                                        recorded_at_ms: now_ms(),
                                                        code: fast_judging::MEMO_IGNORED
                                                            .to_string(),
                                                        upstream: None,
                                                    },
                                                );
                                                memo_changed = true;
                                            }
                                        } else {
                                            // Uncommitted changes, unmarked
                                            // deletions and commits not
                                            // contained are remembered with the
                                            // signal that would lift them.
                                            let remembered = if cheap_keeps {
                                                fast_judging::keep_memo_entry_for(
                                                    code,
                                                    &reason,
                                                    &fast_judging::MemoContext {
                                                        worktree: &candidate.worktree,
                                                        session_ids: &candidate_ids,
                                                        policy: &memo_policy,
                                                        upstream_tip: Some(upstream.1.as_str()),
                                                        removal_attempt_recorded: code
                                                            == fast_judging::MEMO_UNMARKED_DELETIONS
                                                            && self.removal_attempt_any(
                                                                &candidate.worktree,
                                                            ),
                                                        now_ms: now_ms(),
                                                    },
                                                    signal_before.as_ref(),
                                                    judged_from_ms,
                                                )
                                            } else {
                                                None
                                            };
                                            match remembered {
                                                Some(entry) => {
                                                    memo.entries
                                                        .insert(worktree_key.clone(), entry);
                                                    memo_changed = true;
                                                }
                                                None => {
                                                    memo_changed |= memo
                                                        .entries
                                                        .remove(&worktree_key)
                                                        .is_some();
                                                }
                                            }
                                        }
                                        let ownership_reproof = (code
                                            == "ownership_reproof_refused")
                                            .then(|| OWNERSHIP_REPROOF_DEVICE_RENUMBER.to_string());
                                        let gate_keep = (code == "gate_running")
                                            .then(|| gate_keep_kind(&reason))
                                            .flatten()
                                            .map(str::to_string);
                                        report.kept.push(AutoKeptCheckout {
                                            worktree: worktree_key.clone(),
                                            sessions: candidate_ids,
                                            reason,
                                            code: code.to_string(),
                                            ignored_blockers,
                                            ownership_reproof,
                                            gate_keep,
                                        })
                                    }
                                }
                            }
                        } else {
                            report.kept.push(AutoKeptCheckout {
                                worktree: candidate.worktree.to_string_lossy().into_owned(),
                                sessions: candidate.session_ids(),
                                reason: "no fetched remote default branch (origin/HEAD) to prove containment against".into(),
                                ..Default::default()
                            });
                        }
                    }
                    AutoCleanupGroupInspection::Kept(kept) => report.kept.push(kept),
                    AutoCleanupGroupInspection::Deferred => {
                        report.deferred += 1;
                        // A selected-group deferral means its proof exhausted
                        // this tranche. Checkpoint it below, then let the next
                        // pass resume at the following complete group.
                        stop_for_deadline = true;
                    }
                }
                if priority.is_some() || queued_merged.is_some() {
                    priority_examined += 1;
                    crate::phase_telemetry::add("auto_cleanup_priority_examined", Duration::ZERO);
                }
                if priority.is_none() {
                    cursor.after_session_id = cursor_session_id;
                    self.persist_auto_cleanup_cursor(&cursor, &mut expected_cursor)?;
                }
                if let Some(merged) = priority.or(queued_merged) {
                    // A priority group never moves the lap cursor. Remember
                    // every judged one, selected and deferred included (and a
                    // queued one the lap judged), so the next pass judges
                    // others and the lap moves on.
                    let outcome = if selected.len() > selected_before {
                        priority_selected += 1;
                        PriorityOutcome::Selected
                    } else if stop_for_deadline || report.deferred > deferred_before {
                        PriorityOutcome::Deferred
                    } else {
                        PriorityOutcome::Kept
                    };
                    // A keep only a state change can lift is remembered with
                    // that state, so later passes skip it until it changes.
                    let stable = match report.kept.get(kept_before..) {
                        Some([kept]) if outcome == PriorityOutcome::Kept => {
                            let code = if kept.code.is_empty() {
                                kept_reason_code(&kept.reason)
                            } else {
                                kept.code.as_str()
                            };
                            StablePriorityKeep::for_kept_group(&group, code, &kept.ignored_blockers)
                        }
                        _ => None,
                    };
                    priority_memo.remember_with(worktree_key, merged, outcome, stable, now_ms());
                    priority_memo_changed = true;
                }
                if stop_for_deadline || selected.len() >= max_selected.max(1) {
                    stop_pass = true;
                    break;
                }
            }
            if lap_limit.is_some_and(|limit| lap_judged >= limit) {
                stop_pass = true;
            }
            first_page = false;
            // Under capacity pressure, a bounded pass moves on to the next page
            // of closed checkouts while time remains, up to the end of the
            // current lap.
            if stop_pass
                || !multi_page
                || selected.len() >= max_selected.max(1)
                || deadline_expired(deadline)
                || self.store().cleanup_cohort_group_count(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                    cursor.after_session_id,
                    cursor.high_water_session_id,
                )? == 0
            {
                break;
            }
        }
        if memo_changed {
            memo.entries
                .retain(|worktree, _| Path::new(worktree).is_dir());
            if memo.entries.len() > KEEP_MEMO_MAX_ENTRIES {
                let mut ages = memo
                    .entries
                    .iter()
                    .map(|(worktree, entry)| (entry.recorded_at_ms, worktree.clone()))
                    .collect::<Vec<_>>();
                ages.sort();
                let excess = memo.entries.len() - KEEP_MEMO_MAX_ENTRIES;
                for (_, worktree) in ages.into_iter().take(excess) {
                    memo.entries.remove(&worktree);
                }
            }
            let text =
                serde_json::to_string(&memo).expect("serializing the keep memo is infallible");
            self.store().meta_set(KEEP_MEMO_KEY, &text)?;
        }
        if priority_memo_changed {
            priority_memo.prune(now_ms());
            let text = serde_json::to_string(&priority_memo)
                .expect("serializing the priority memo is infallible");
            self.store().meta_set(PRIORITY_MEMO_KEY, &text)?;
        }
        report.blocked_by_ignored = blocked_by_ignored_from_memo(&memo);
        crate::phase_telemetry::add("auto_cleanup_removal_scan", scan_elapsed);
        report.lanes = Some(AutoCleanupLanes {
            removal_examined: examined,
            removal_memo_skips: memo_skips,
            removal_scan_ms: duration_ms(Some(scan_elapsed)),
            removal_priority_examined: priority_examined,
            removal_priority_selected: priority_selected,
            removal_priority_memo_skips: priority_memo_skips,
            removal_probe_ms: duration_ms(Some(probe_elapsed)),
            removal_gate_checks: gate_witnesses.stats,
            removal_db_in_grace: db_in_grace,
            removal_db_session_open: db_session_open,
            removal_priority_db_skips: priority_db_skips,
            removal_memo_hits: memo_hits,
            removal_check_timings: fast_judging::take_check_timings(),
            ..AutoCleanupLanes::default()
        });
        // The current deferred group, if any, was counted above and the cursor
        // persisted through it. On an early deadline break it still points to
        // the prior group, so this adds the unvisited suffix in either case.
        report.deferred += self.store().cleanup_cohort_group_count(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            cursor.after_session_id,
            cursor.high_water_session_id,
        )?;
        #[cfg(test)]
        if SELECTION_EXHAUSTS_ITS_SHARE.with(std::cell::Cell::get)
            && let Some(deadline) = deadline
        {
            // Stand-in for a selection whose proofs use every millisecond
            // it is given.
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        Ok(AutoCleanupPlan {
            report,
            policy,
            upstream,
            selected,
            deadline,
            alias_refresh_generation,
            bound_revalidation: false,
        })
    }
}
