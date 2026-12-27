//! Retiring the scratch of closed sessions and finished commands.

use super::*;

impl Broker {
    /// Judge one scratch directory of a closed (or replaced) session and move
    /// it into the trash when nothing uses it. The failure of a move that
    /// failed, for the pass's stop rule.
    pub(super) fn retire_closed_scratch(
        &self,
        record: &ScratchRecord,
        run: &mut RetireRun,
        report: &mut ScratchRetireReport,
    ) -> Option<MoveFailure> {
        report.examined += 1;
        let path = record.path();
        let snapshot = match run.process_use() {
            Ok(snapshot) => snapshot,
            Err(_) => {
                self.remember_scratch_keep(record, "process_use_unknown", report);
                return None;
            }
        };
        if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &path).is_some() {
            self.remember_scratch_keep(record, "process_using_scratch", report);
            return None;
        }
        // A replaced directory belongs to a session that is still open,
        // whose agent may have entered it since the run's observation
        // (which can be minutes old): ask again, right before the claim
        // and the rename.
        if record.superseded {
            crate::phase_telemetry::add(
                "session_scratch_superseded_fresh_observation",
                Duration::ZERO,
            );
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                SUPERSEDED_PROCESS_USE_BUDGET,
            );
            if matches!(fresh, crate::reclaim::OpenFileSnapshot::Incomplete { .. }) {
                self.remember_scratch_keep(record, "process_use_unknown", report);
                return None;
            }
            if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, &path).is_some() {
                self.remember_scratch_keep(record, "process_using_scratch", report);
                return None;
            }
        }
        // The rename, and the record it rests on, under the lifecycle
        // claim taken without waiting: a foreground command never queues
        // behind this pass.
        let _claim = match self.try_claim_worktree_lifecycle("retire") {
            Ok(Some(claim)) => claim,
            Ok(None) | Err(_) => {
                self.remember_scratch_keep(record, "lifecycle_busy", report);
                return None;
            }
        };
        let unchanged = self
            .session_scratch_records()
            .get(&record.key())
            .is_some_and(|stored| stored.inode == record.inode && stored.device == record.device);
        if !unchanged {
            self.remember_scratch_keep(record, "changed", report);
            return None;
        }
        // A remount gives the volume a new device number: re-identify
        // under the claim before judging the identity.
        let mut current = record.clone();
        if matches!(
            crate::session_scratch::verify(&current),
            Err(Refusal::IdentityChanged | Refusal::CrossesDevice)
        ) && let Some(updated) = self.reidentify_scratch_record(&current)
        {
            current = updated;
        }
        let moved = crate::session_scratch::move_to_trash(&current, &mut |dir, entry, row| {
            self.record_checkout_trash_row(dir, entry, row)
        });
        match moved {
            Ok(moved) => {
                crate::warn_unrecorded(
                    "confirm a scratch directory's trash entry",
                    self.record_checkout_trash_row(&moved.trash_dir, &moved.entry, moved.row),
                );
                self.forget_scratch_record(record);
                report.retired += 1;
                crate::phase_telemetry::add("session_scratch_retired", Duration::ZERO);
                None
            }
            Err(Refusal::Missing) if crate::session_scratch::pool_unavailable(record) => {
                // The volume is not mounted (or an empty mount point stands
                // in for it): the directory is not gone, only out of reach.
                self.remember_scratch_keep(record, "pool_unavailable", report);
                None
            }
            Err(Refusal::Missing) => {
                self.forget_scratch_record(record);
                report.forgotten_missing += 1;
                crate::phase_telemetry::add("session_scratch_missing_forgotten", Duration::ZERO);
                None
            }
            Err(refusal) => {
                self.remember_scratch_keep(record, refusal.code(), report);
                let Refusal::Failed(failure) = refusal else {
                    return None;
                };
                let key = failure.key();
                *report.kept_causes.entry(key.clone()).or_default() += 1;
                crate::phase_telemetry::add_keyed(
                    MOVE_FAILURES_ATTACHMENT,
                    &format!("session_scratch.{key}"),
                    Duration::ZERO,
                );
                Some(failure)
            }
        }
    }

    /// Move the finished command runs of an open session's scratch
    /// directory into the pool's trash: none may be in use (the run's
    /// open-file observation), and each must verify
    /// ([`crate::session_scratch::move_finished_run_to_trash`]). The paced
    /// host deleter unlinks them later, after its own observation. Every
    /// keep is counted by reason.
    ///
    /// Runs are taken in name order after `after` (the record's run cursor),
    /// so a run that fails every time cannot hide the runs behind it: a
    /// failed move that is not systemic passes to the next run, and only
    /// [`MOVE_FAILURES_BEFORE_STOP`] failed moves in a row pass to the next
    /// record (the record is judged, its run cursor kept past them). A
    /// systemic failure, the deadline or the move cap leaves the record
    /// unjudged, its run cursor past the runs it judged. A systemic failure
    /// confined to the record's pool or volume closes it for the pass
    /// (`blocked`) and judges the record, its run cursor before the failing
    /// run; only one that affects the whole process stops the phase.
    pub(super) fn retire_finished_command_temps(
        &self,
        record: &ScratchRecord,
        after: Option<&str>,
        run: &mut RetireRun,
        phase: &mut Phase,
        blocked: &mut Blocked,
        report: &mut ScratchRetireReport,
    ) -> RunsVisit {
        if after.is_some() {
            crate::phase_telemetry::add("command_temp_run_cursor_resumed", Duration::ZERO);
        }
        let listing =
            crate::session_scratch::finished_runs_after(record, after, FINISHED_RUNS_PER_PASS);
        let finished = listing.runs;
        if finished.is_empty() {
            return RunsVisit {
                judged: true,
                found_none: true,
                ..RunsVisit::default()
            };
        }
        let _span = crate::phase_telemetry::span("command_temp_retire");
        let Ok(snapshot) = run.process_use() else {
            for _ in &finished {
                keep_command_temp(report, "process_use_unknown");
            }
            crate::phase_telemetry::add("command_temp_kept_process_use_unknown", Duration::ZERO);
            return RunsVisit {
                judged: true,
                run_cursor: after.map(str::to_owned),
                ended_failing: false,
                found_none: false,
            };
        };
        let mut failures_in_a_row = 0_usize;
        let mut last_judged: Option<&str> = None;
        for finished_run in &finished {
            if !phase.may_continue(report) {
                return RunsVisit {
                    judged: false,
                    run_cursor: resume_after(last_judged, after),
                    ended_failing: false,
                    found_none: false,
                };
            }
            let path = finished_run.path(record);
            if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &path).is_some() {
                keep_command_temp(report, "in_use");
                crate::phase_telemetry::add("command_temp_kept_in_use", Duration::ZERO);
                failures_in_a_row = 0;
                last_judged = Some(finished_run.name.as_str());
                continue;
            }
            let moved = crate::session_scratch::move_finished_run_to_trash(
                record,
                finished_run,
                &mut |dir, entry, row| self.record_checkout_trash_row(dir, entry, row),
            );
            let failure = match moved {
                Ok(moved) => {
                    crate::warn_unrecorded(
                        "confirm a command temp directory's trash entry",
                        self.record_checkout_trash_row(&moved.trash_dir, &moved.entry, moved.row),
                    );
                    if let Some(alias) = &finished_run.marker.alias {
                        crate::command_temp::remove_alias(alias, &path);
                    }
                    crate::session_scratch::forget_finished_run(record, finished_run);
                    report.command_temps_retired += 1;
                    crate::phase_telemetry::add("command_temp_retired", Duration::ZERO);
                    None
                }
                Err(Refusal::Missing) => {
                    // The run is gone (removed by hand): drop its marker and
                    // its alias, which no longer resolves.
                    if let Some(alias) = &finished_run.marker.alias {
                        crate::command_temp::remove_alias(alias, &path);
                    }
                    crate::session_scratch::forget_finished_run(record, finished_run);
                    crate::phase_telemetry::add("command_temp_missing_forgotten", Duration::ZERO);
                    None
                }
                Err(Refusal::Failed(failure)) => {
                    let key = failure.key();
                    keep_command_temp(report, &format!("move_failed.{key}"));
                    crate::phase_telemetry::add("command_temp_kept_move_failed", Duration::ZERO);
                    crate::phase_telemetry::add_keyed(
                        MOVE_FAILURES_ATTACHMENT,
                        &format!("command_temp.{key}"),
                        Duration::ZERO,
                    );
                    Some(failure)
                }
                Err(refusal) => {
                    keep_command_temp(report, refusal.code());
                    crate::phase_telemetry::add("command_temp_kept_refused", Duration::ZERO);
                    None
                }
            };
            match failure {
                Some(failure) if failure.systemic() && blocked.close(failure, record) => {
                    // Confined to this record's pool or volume: the record
                    // is judged (its run cursor before the failing run, so
                    // a later lap retries it first) and the phase goes on
                    // with the other pools.
                    return RunsVisit {
                        judged: true,
                        run_cursor: resume_after(last_judged, after),
                        ended_failing: true,
                        found_none: false,
                    };
                }
                Some(failure) if failure.systemic() => {
                    phase.stop_systemic(report, "command_temp_retire_stopped_after_failures");
                    return RunsVisit {
                        judged: false,
                        run_cursor: resume_after(last_judged, after),
                        ended_failing: true,
                        found_none: false,
                    };
                }
                Some(_) => failures_in_a_row += 1,
                None => failures_in_a_row = 0,
            }
            last_judged = Some(finished_run.name.as_str());
            if failures_in_a_row >= MOVE_FAILURES_BEFORE_STOP {
                crate::phase_telemetry::add(
                    "command_temp_record_passed_after_failures",
                    Duration::ZERO,
                );
                return RunsVisit {
                    judged: true,
                    run_cursor: resume_after(last_judged, after),
                    ended_failing: true,
                    found_none: false,
                };
            }
        }
        RunsVisit {
            judged: true,
            run_cursor: if listing.complete {
                None
            } else {
                resume_after(last_judged, after)
            },
            ended_failing: failures_in_a_row > 0,
            found_none: false,
        }
    }
}
