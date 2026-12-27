//! Retiring session scratch.

use super::*;

impl Broker {
    /// Retire scratch directories whose session is closed (or gone), and
    /// those replaced by a fresh one, then the finished command runs of open
    /// sessions, within `budget`. See the module documentation for the rules.
    ///
    /// On the busiest repository a pass judged 650 records in key order
    /// from the first one, with a descriptor walk from `/` per open session,
    /// and its 5 s ran out before the newest sessions (whose ids sort last)
    /// were reached: six passes in eight examined nothing. A cheap
    /// classification then came first, but it still listed the done
    /// container of every open session (about 600, nearly all without a
    /// finished run): 2 to 3.4 s, never a whole lap in one pass. Now the
    /// sessions' states are one store read, and a done container is listed
    /// only when its record is due: a finished-run signal names it
    /// ([`crate::session_scratch::signal_finished_run`]), its last listing
    /// showed a finished run, or the hourly full listing lap reached it. The
    /// run's open-file observation is taken outside the budget, the closed
    /// directories and the command runs each get a share of it, and each
    /// phase resumes after the record where the previous pass stopped.
    ///
    /// That design made the classification slower on the busiest
    /// repository (2.1 to 5.6 s against about 2 s): the container listing
    /// (0.02 to 1.9 s there, while the volume was busy) and the signal
    /// clear ran outside the 2 s budget, at least one listing ran past it,
    /// and the first full listing lap put every open record (about 600) due
    /// at once, so every pass spent its whole budget listing 1 to 22 of
    /// them. Now the budget is taken before the container listing, the
    /// clear runs only when there is a signal to clear, the lap is paced
    /// (its share of the records per pass, with its own 0.5 s budget), and
    /// the probes of closed records have their own 0.5 s budget: an idle
    /// pass costs one store read, one container listing and the lap's
    /// share.
    pub(crate) fn retire_session_scratch(
        &self,
        run: &mut RetireRun,
        budget: Duration,
        latest: Instant,
    ) -> ScratchRetireReport {
        let _span = crate::phase_telemetry::span("session_scratch_retire_pass");
        let records = self.session_scratch_records();
        let mut report = ScratchRetireReport {
            records: records.len(),
            ..ScratchRetireReport::default()
        };
        let mut pools =
            std::collections::BTreeMap::<PathBuf, std::collections::BTreeSet<String>>::new();
        for record in records.values() {
            pools
                .entry(record.pool.clone())
                .or_default()
                .insert(record.entry.clone());
        }
        let cursor: ScratchRetireCursor = self.meta_json(SESSION_SCRATCH_CURSOR_KEY);
        let mut next = ScratchRetireCursor {
            command_temp_runs: cursor
                .command_temp_runs
                .iter()
                .filter(|(key, _)| records.contains_key(*key))
                .map(|(key, run)| (key.clone(), run.clone()))
                .collect(),
            ..ScratchRetireCursor::default()
        };
        // Classify every record from its session's state (one store read,
        // no filesystem access), then touch the filesystem only where there
        // can be work, each step within its own budget: the classification
        // (each pool's container listing, the signal clear, the listings of
        // the records due for one, at least one), the full listing lap's
        // paced share, and the probes of closed records whose directory may
        // be gone. On the busiest repository one directory operation took
        // from under 1 ms to about 1 s depending on what else used the
        // volume, so every step counts its operations under a span of its
        // own, and none runs outside a budget.
        // Keys this pass proved need no listing: records it classified as
        // retired, and records whose listing showed no finished run. The
        // final cursor write removes them from the stored due set, and keeps
        // every other key a concurrent pass stored.
        let mut dropped = std::collections::BTreeSet::<String>::new();
        let now_ms = crate::clock::epoch_ms();
        let (mut closed, mut pending, mut due, containers, open) = {
            let _classify = crate::phase_telemetry::span("session_scratch_retire_classify");
            // Taken first: the container listing and the signal clear are
            // charged to it too.
            let deadline = (Instant::now() + classify_budget()).min(latest);
            let classes = self.scratch_record_classes(&records);
            let mut closed = Vec::new();
            let mut open = std::collections::BTreeSet::<&str>::new();
            for (key, record) in &records {
                match classes.get(key.as_str()) {
                    Some(RecordClass::Retire) => {
                        dropped.insert(key.clone());
                        closed.push((key.as_str(), record));
                    }
                    Some(RecordClass::Open) => {
                        open.insert(key.as_str());
                    }
                    Some(RecordClass::Unknown) | None => {
                        self.remember_scratch_keep(record, "session_unknown", &mut report);
                    }
                }
            }

            // What is due for a listing: what the last pass left due, and
            // every record a finished-run signal names (one listing of each
            // pool's container, which also yields the unrecorded entries).
            let mut due = cursor
                .listing_due
                .iter()
                .filter(|key| open.contains(key.as_str()))
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();
            next.full_listing_started_ms = cursor.full_listing_started_ms;
            next.lap_open = cursor.lap_open;
            next.lap_after = cursor.lap_after.clone();
            next.lap_listed = cursor.lap_listed;
            if lap_starts(&cursor, now_ms) {
                crate::phase_telemetry::add("session_scratch_retire_full_listing", Duration::ZERO);
                report.full_listing = true;
                next.full_listing_started_ms = Some(now_ms);
                next.lap_open = true;
                next.lap_after = None;
                next.lap_listed = 0;
            }
            let containers = {
                let _signals = crate::phase_telemetry::span("session_scratch_retire_signals");
                pools
                    .keys()
                    .map(|pool| (pool.clone(), crate::session_scratch::list_container(pool)))
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            for (pool, listing) in &containers {
                for entry in &listing.signals {
                    report.signals += 1;
                    let key = pool
                        .join(crate::session_scratch::SCRATCH_CONTAINER)
                        .join(entry)
                        .to_string_lossy()
                        .into_owned();
                    if open.contains(key.as_str()) {
                        due.insert(key);
                    }
                }
            }
            let to_clear = containers
                .iter()
                .map(|(pool, listing)| {
                    let clear =
                        signals_to_clear(pool, listing, &due, |key| classes.get(key).copied());
                    (pool, clear)
                })
                .filter(|(_, clear)| !clear.is_empty())
                .collect::<Vec<_>>();
            // A signal is cleared only once what it made due is stored, and
            // before any listing: a marker written after its container was
            // listed signals again (its writer writes the signal after the
            // marker), and one written before is seen by the listing. With
            // nothing to clear, nothing is written here (the signals stay;
            // the final cursor write stores what is due).
            if !to_clear.is_empty() {
                let _clear = crate::phase_telemetry::span("session_scratch_retire_signal_clear");
                let stored = self.update_meta_json(
                    SESSION_SCRATCH_CURSOR_KEY,
                    |stored: &mut ScratchRetireCursor| {
                        stored.listing_due.extend(due.iter().cloned());
                    },
                );
                if stored.is_ok() {
                    for (pool, clear) in &to_clear {
                        crate::session_scratch::clear_finished_signals(pool, clear);
                    }
                } else {
                    crate::phase_telemetry::add(
                        "session_scratch_retire_signals_kept",
                        Duration::ZERO,
                    );
                }
            }

            // List the due records, after the last one listed: a record with
            // a finished run stays due (the finished-runs phase takes it), one
            // without leaves.
            let mut pending = Vec::new();
            let mut without_runs = Vec::new();
            let mut last_listed = None;
            let ordered = rotate_after(
                due.iter().map(|key| (key.as_str(), ())).collect(),
                cursor.classify.as_deref(),
            );
            for (key, ()) in ordered {
                if report.listed > 0 && Instant::now() >= deadline {
                    report.classify_incomplete = true;
                    crate::phase_telemetry::add(
                        "session_scratch_retire_classify_stopped",
                        Duration::ZERO,
                    );
                    break;
                }
                let Some((key, record)) = records.get_key_value(key) else {
                    continue;
                };
                report.listed += 1;
                last_listed = Some(key.clone());
                match list_done_container(record, "session_scratch_retire_due_listing", &mut report)
                {
                    crate::session_scratch::RunsHint::Runs => pending.push((key.as_str(), record)),
                    crate::session_scratch::RunsHint::NoRuns => without_runs.push(key.as_str()),
                    // Unreadable (out of descriptors, denied, an I/O error):
                    // it says nothing, so the record stays due.
                    crate::session_scratch::RunsHint::Unknown => {}
                }
            }
            for key in without_runs {
                due.remove(key);
                dropped.insert(key.to_owned());
            }
            next.classify = last_listed.or_else(|| cursor.classify.clone());
            (closed, pending, due, containers, open)
        };

        // The full listing lap's share: the open records after where the lap
        // stopped, in key order, as many as keep it on pace (at least one
        // when it owes any), within its own budget. A record already due, or
        // listed above, is reached without a listing of its own. One whose
        // listing shows a finished run is taken this pass and stays due; one
        // whose listing could not be read becomes due (listed again by the
        // next pass); one with none needs nothing. The lap ends once it
        // reached the last open record.
        if next.lap_open {
            let _lap = crate::phase_telemetry::span("session_scratch_retire_lap");
            let lap_deadline = (Instant::now() + share_budget(SCRATCH_LAP_BUDGET)).min(latest);
            let keys = open.iter().copied().collect::<Vec<_>>();
            let start = next
                .lap_after
                .as_deref()
                .map_or(0, |after| keys.partition_point(|key| *key <= after));
            let owed = lap_quota(
                keys.len(),
                next.lap_listed,
                now_ms - next.full_listing_started_ms.unwrap_or(now_ms),
            );
            let mut listed_now = 0_usize;
            let mut went_round = true;
            for key in &keys[start..] {
                let key = *key;
                if !due.contains(key) && !dropped.contains(key) {
                    if listed_now >= owed || (listed_now > 0 && Instant::now() >= lap_deadline) {
                        went_round = false;
                        break;
                    }
                    let Some(record) = records.get(key) else {
                        continue;
                    };
                    listed_now += 1;
                    report.listed += 1;
                    report.lap_listed += 1;
                    match list_done_container(
                        record,
                        "session_scratch_retire_lap_listing",
                        &mut report,
                    ) {
                        crate::session_scratch::RunsHint::Runs => {
                            due.insert(key.to_owned());
                            pending.push((key, record));
                        }
                        crate::session_scratch::RunsHint::Unknown => {
                            due.insert(key.to_owned());
                        }
                        crate::session_scratch::RunsHint::NoRuns => {}
                    }
                }
                next.lap_after = Some(key.to_owned());
                next.lap_listed += 1;
            }
            if went_round {
                crate::phase_telemetry::add("session_scratch_retire_lap_completed", Duration::ZERO);
                next.lap_open = false;
                next.lap_after = None;
                next.lap_listed = 0;
            } else {
                let reached = next
                    .lap_after
                    .as_deref()
                    .map_or(0, |after| keys.partition_point(|key| *key <= after));
                report.lap_remaining = keys.len() - reached;
            }
        }
        // Both phases take their records in key order, each from its own
        // cursor.
        //
        // Invariant: every closed (or replaced) record is classified on
        // every pass, so the closed phase reaches each one within as many
        // passes as there are closed records. A finished run's record is due
        // from the pass after its marker was written (its signal), or within
        // the full listing lap (started hourly, paced over half an hour, its
        // share bounded per pass) when the signal could not be written; a due
        // record is listed within as many passes as there are due records
        // (at least one listing per pass, resuming after the last one), stays
        // due while its listing shows a finished run, and is then judged by
        // the finished-runs phase within as many passes as there are records
        // with finished runs, plus one per finished run. All of this given
        // passes whose open-file observation succeeds and whose moves do not
        // fail with a cause that affects the whole process (out of
        // descriptors). A failure confined to one pool's trash or store row,
        // or to one volume, closes only that pool or volume for the pass; its
        // records are retried on a later lap. A record cut short by the
        // deadline or a move cap keeps a run cursor past the runs it judged.
        closed.sort_by(|left, right| left.0.cmp(right.0));
        pending.sort_by(|left, right| left.0.cmp(right.0));
        closed = rotate_after(closed, cursor.closed.as_deref());
        pending = rotate_after(pending, cursor.command_temps.as_deref());
        // A closed record whose directory is proven gone (the same proof as
        // a move's: the walk without links finds no entry, and the pool is
        // on a mounted volume) has nothing to move: forget it now, with no
        // open-file observation and no lifecycle claim. On a volume that is
        // away it stays, and is judged as before. Probed in the closed
        // phase's order (from its cursor), at least one, within their own
        // budget.
        if !closed.is_empty() {
            let _probes = crate::phase_telemetry::span("session_scratch_retire_probes");
            let probe_deadline = (Instant::now() + share_budget(SCRATCH_PROBE_BUDGET)).min(latest);
            closed.retain(|(_, record)| {
                if report.probed > 0 && Instant::now() >= probe_deadline {
                    return true;
                }
                report.probed += 1;
                let verified = {
                    let _probe = crate::phase_telemetry::span("session_scratch_retire_probe");
                    crate::session_scratch::verify(record)
                };
                match verified {
                    Err(Refusal::Missing) if !crate::session_scratch::pool_unavailable(record) => {
                        self.forget_scratch_record(record);
                        report.forgotten_missing += 1;
                        crate::phase_telemetry::add(
                            "session_scratch_missing_forgotten_early",
                            Duration::ZERO,
                        );
                        false
                    }
                    _ => true,
                }
            });
        }
        report.sessions_with_finished_runs = pending.len();
        // The run's open-file observation, when this pass is the first to
        // need it, before the budget starts: `lsof` alone can take 10 s on
        // the busiest machine. The run keeps a failed observation, so when
        // it failed nothing is judged and the cursors stay where they are.
        let observed = (closed.is_empty() && pending.is_empty()) || run.process_use().is_ok();
        if !observed {
            report.process_use_unknown = true;
            crate::phase_telemetry::add(
                "session_scratch_retire_process_use_unknown",
                Duration::ZERO,
            );
            next.closed = cursor.closed.clone();
            next.command_temps = cursor.command_temps.clone();
        } else {
            let started = Instant::now();
            let deadline = (started + budget).min(latest);
            let closed_deadline = if pending.is_empty() {
                deadline
            } else {
                (started + budget / 2).min(latest)
            };
            // A systemic failure confined to one pool or volume closes it
            // for the rest of the pass; only one that affects the whole
            // process stops a phase.
            let mut blocked = Blocked::default();

            let mut phase = Phase::new(closed_deadline);
            for (key, record) in &closed {
                if blocked.skips(record, &mut report) {
                    phase.last_done = Some((*key).to_owned());
                    continue;
                }
                if !phase.may_continue(&mut report) {
                    break;
                }
                let failure = self.retire_closed_scratch(record, run, &mut report);
                let stop_now = failure
                    .is_some_and(|failure| failure.systemic() && !blocked.close(failure, record));
                phase.note(
                    failure,
                    stop_now,
                    "session_scratch_retire_stopped_after_failures",
                );
                phase.last_done = Some((*key).to_owned());
            }
            let closed_cursor = phase.cursor(cursor.closed.clone());

            let mut phase = Phase::new(pending_phase_deadline(
                started,
                budget,
                Instant::now(),
                latest,
            ));
            for (key, record) in &pending {
                if blocked.skips(record, &mut report) {
                    phase.last_done = Some((*key).to_owned());
                    continue;
                }
                if !phase.may_start(&mut report) {
                    break;
                }
                let after = next.command_temp_runs.get(*key).cloned();
                let visit = self.retire_finished_command_temps(
                    record,
                    after.as_deref(),
                    run,
                    &mut phase,
                    &mut blocked,
                    &mut report,
                );
                match visit.run_cursor {
                    Some(run_name) => {
                        next.command_temp_runs.insert((*key).to_owned(), run_name);
                    }
                    None => {
                        next.command_temp_runs.remove(*key);
                    }
                }
                // A record left before all its runs were judged (the
                // deadline, the move cap, or a failure that affects the
                // whole process) is not judged: the next pass starts with
                // it, at its run cursor.
                if !visit.judged {
                    break;
                }
                // A verified listing that found no finished run (the hint
                // listing saw a name the verified one refuses) leaves the
                // due set: a new marker signals again.
                if visit.found_none {
                    due.remove(*key);
                    dropped.insert((*key).to_owned());
                }
                phase.note_record(
                    visit.ended_failing,
                    "command_temp_retire_stopped_after_failures",
                );
                phase.last_done = Some((*key).to_owned());
            }
            let pending_cursor = phase.cursor(cursor.command_temps.clone());

            next.closed = closed_cursor;
            next.command_temps = pending_cursor;
        }
        // Records still due for a listing are more to do only when this pass
        // retired or forgot something: a volume where listing is always slow
        // but nothing is retired stays on the normal cadence.
        if report.classify_incomplete
            && report.retired + report.forgotten_missing + report.command_temps_retired > 0
        {
            report.more_remaining = true;
        }
        report.listing_due = due.len();
        next.listing_due = due;
        self.record_scratch_keeps(&mut report);

        if next != cursor {
            // Another pass may have stored due keys since this one read the
            // cursor: merge, never replace, the due set. A key whose record
            // is gone by now is dropped too, so the set cannot grow forever.
            let current = self.session_scratch_records();
            crate::warn_unrecorded(
                "record where the scratch retirement pass stopped",
                self.update_meta_json(
                    SESSION_SCRATCH_CURSOR_KEY,
                    |stored: &mut ScratchRetireCursor| {
                        *stored =
                            merged_cursor(stored, &next, &dropped, |key| current.contains_key(key));
                    },
                ),
            );
        }
        // A stop after failed moves is not "more to do": the next periodic
        // run retries, and a failure that never clears must not keep the
        // lane on its busy cadence.
        crate::phase_telemetry::attach(
            "session_scratch_retire",
            serde_json::json!({
                "records": report.records,
                "examined": report.examined,
                "retired": report.retired,
                "forgotten_missing": report.forgotten_missing,
                "kept": report.kept,
                "kept_causes": report.kept_causes,
                "more_remaining": report.more_remaining,
                "stopped_after_failures": report.stopped_after_failures,
                "classify_incomplete": report.classify_incomplete,
                "process_use_unknown": report.process_use_unknown,
                "skipped_closed_scope": report.skipped_closed_scope,
                "sessions_with_finished_runs": report.sessions_with_finished_runs,
                "command_temps_retired": report.command_temps_retired,
                "command_temps_kept": report.command_temps_kept,
                "command_temps_kept_by_reason": report.command_temps_kept_by_reason,
                "listed": report.listed,
                "lap_listed": report.lap_listed,
                "lap_remaining": report.lap_remaining,
                "probed": report.probed,
                "signals": report.signals,
                "listing_due": report.listing_due,
                "listing_unknown": report.listing_unknown,
                "full_listing": report.full_listing,
            }),
        );
        for (pool, recorded) in &pools {
            let Some(listing) = containers.get(pool) else {
                continue;
            };
            for name in
                crate::session_scratch::unrecorded_in(listing, recorded, UNRECORDED_NAMES_MAX)
            {
                if report.unrecorded.len() >= UNRECORDED_NAMES_MAX {
                    break;
                }
                crate::phase_telemetry::add("session_scratch_unrecorded", Duration::ZERO);
                report.unrecorded.push(name);
            }
        }
        report
    }
}
