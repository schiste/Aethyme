//! The pass that strips idle open checkouts.

use super::*;

impl Broker {
    /// Strip catalogued regenerable directories from open sessions idle
    /// past `[cleanup] idle_strip_after_hours`, oldest activity first, at
    /// most `cap` checkouts, until `deadline`, with the evidence of `run`
    /// (one open-file observation for the whole pass). See the module
    /// documentation for the rules.
    pub(crate) fn strip_idle_open_checkouts(
        &mut self,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
        cap: usize,
    ) -> IdleStripReport {
        let _span = crate::phase_telemetry::span("checkout_idle_strip_pass");
        let mut report = IdleStripReport::default();
        let idle_after_ms = crate::auto_cleanup::idle_strip_after_ms(self.main_root());
        if idle_after_ms <= 0 {
            crate::phase_telemetry::add("checkout_idle_strip_off", Duration::ZERO);
            return report;
        }
        // Proving a checkout idle needs the process table, which a sandboxed
        // process cannot read: such passes examined 387 checkouts in a day on
        // the busiest repository and stripped none. The recorded backlog
        // stands until an unsandboxed pass counts it again.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            report.idle_backlog = self.meta_json(IDLE_STRIP_BACKLOG_KEY);
            return report;
        }
        let deadline = deadline.min(run.deadline());
        let now_ms = crate::clock::epoch_ms();
        let open: Vec<Session> = match self.store_ref().live_sessions() {
            Ok(sessions) => sessions
                .into_iter()
                .filter(|session| {
                    session.cleanup_state == crate::SessionCleanupState::Open
                        && session.origin == crate::SessionOrigin::Spawned
                })
                .collect(),
            Err(error) => {
                crate::warn_unrecorded::<(), _>("list idle open sessions", Err(error));
                return report;
            }
        };
        let mut idle = open
            .iter()
            .filter(|session| now_ms.saturating_sub(session.last_activity_at) >= idle_after_ms)
            .cloned()
            .collect::<Vec<_>>();
        idle.sort_by_key(|session| (session.last_activity_at, session.id));
        // Foreground work (an install, a gate) writing on the checkouts'
        // volume has the disk first: examine only a few this pass.
        let cap = {
            let _span = crate::phase_telemetry::span("checkout_idle_strip_foreground_check");
            let device = idle
                .first()
                .and_then(|session| Path::new(&session.worktree_path).parent())
                .and_then(crate::foreground_io::device_of);
            if device.is_some_and(|device| crate::foreground_io::active_on(&[device])) {
                crate::phase_telemetry::add(
                    "checkout_idle_strip_yielded_to_foreground",
                    Duration::ZERO,
                );
                cap.min(IDLE_STRIP_FOREGROUND_CAP)
            } else {
                cap
            }
        };
        // A memo written under older coverage rules is set aside: every
        // idle session is examined once more under the current ones.
        let rules: u32 = self.meta_json(IDLE_STRIP_RULES_KEY);
        let effective = crate::auto_cleanup::effective_venv_markers_checked(self.main_root());
        let venv_markers = effective.names;
        let markers_changed = crate::auto_cleanup::venv_markers_gained(
            &self.meta_json::<Vec<String>>(IDLE_STRIP_MARKERS_KEY),
            &venv_markers,
        );
        if markers_changed {
            crate::phase_telemetry::add("checkout_idle_strip_memo_markers_changed", Duration::ZERO);
        }
        let memo_outdated = rules != IDLE_STRIP_RULES || markers_changed;
        let handled: BTreeMap<i64, i64> = if memo_outdated {
            crate::phase_telemetry::add("checkout_idle_strip_memo_outdated", Duration::ZERO);
            BTreeMap::new()
        } else {
            self.meta_json(IDLE_STRIP_DONE_KEY)
        };
        let idle_hours = idle_after_ms / 3_600_000;
        let max_age_ms = artifact_max_age_ms(self.storage_context().host_state_dir.as_deref());
        let handled_max_age: BTreeMap<i64, i64> = if max_age_ms.is_some() && !memo_outdated {
            self.meta_json(IDLE_STRIP_MAX_AGE_DONE_KEY)
        } else {
            BTreeMap::new()
        };
        let refused_before: BTreeMap<i64, (i64, i64)> = if markers_changed {
            BTreeMap::new()
        } else {
            self.meta_json(IDLE_STRIP_REFUSED_KEY)
        };
        let mut newly_refused: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
        let mut cleared_refusals: Vec<i64> = Vec::new();
        let mut newly_handled = BTreeMap::new();
        let mut newly_handled_max_age = BTreeMap::new();
        let mut listed = 0_usize;
        for session in &idle {
            let past_max_age = max_age_ms
                .is_some_and(|age| now_ms.saturating_sub(session.last_activity_at) >= age);
            let handled_now = if past_max_age {
                handled_max_age.get(&session.id) == Some(&session.last_activity_at)
            } else {
                handled.get(&session.id) == Some(&session.last_activity_at)
            };
            if handled_now {
                report.skipped_handled += 1;
                continue;
            }
            if refused_before
                .get(&session.id)
                .is_some_and(|(activity, at)| {
                    *activity == session.last_activity_at
                        && now_ms.saturating_sub(*at) < IDLE_STRIP_REFUSAL_BACKOFF_MS
                })
            {
                report.skipped_backoff += 1;
                crate::phase_telemetry::add("checkout_idle_strip_skipped_backoff", Duration::ZERO);
                continue;
            }
            report.idle_backlog += 1;
            if listed >= cap || Instant::now() >= deadline {
                report.strip.more_remaining = true;
                continue;
            }
            listed += 1;
            report.strip.checkouts_examined += 1;
            crate::phase_telemetry::add("checkout_idle_strip_examined", Duration::ZERO);
            let checkout_deadline = deadline.min(Instant::now() + IDLE_STRIP_CHECKOUT_BUDGET);
            let transient_before = super::super::strip::transient_refusals(&report.strip);
            match self.strip_idle_checkout(
                session,
                run,
                checkout_deadline,
                &venv_markers,
                max_age_ms
                    .filter(|_| past_max_age)
                    .map(|age| now_ms.saturating_sub(age)),
                &mut report,
            ) {
                IdleStrip::Done(stripped, on_demand) => {
                    if transient_before == super::super::strip::transient_refusals(&report.strip) {
                        cleared_refusals.push(session.id);
                        newly_handled.insert(session.id, session.last_activity_at);
                        if past_max_age {
                            newly_handled_max_age.insert(session.id, session.last_activity_at);
                        }
                    }
                    if stripped.is_empty() {
                        crate::phase_telemetry::add(
                            "checkout_idle_strip_nothing_found",
                            Duration::ZERO,
                        );
                        continue;
                    }
                    report.strip.checkouts_stripped += 1;
                    report.strip.directories_stripped += stripped.len();
                    report.idle_backlog = report.idle_backlog.saturating_sub(1);
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_stripped_checkout",
                        Duration::ZERO,
                    );
                    if stripped.len() == on_demand.len() {
                        // Only Cargo targets: Cargo rebuilds them, so the
                        // preparation stays fresh and no notice is needed.
                        crate::phase_telemetry::add(
                            "checkout_idle_strip_max_age_targets_only",
                            Duration::ZERO,
                        );
                        continue;
                    }
                    crate::warn_unrecorded(
                        "mark an idle-stripped session's preparation stale",
                        crate::preparation::mark_stripped(self.main_root(), session.id, &stripped)
                            .map_err(|error| error.to_string()),
                    );
                    let notice = write_idle_strip_notice(
                        Path::new(&session.worktree_path),
                        session.id,
                        &stripped,
                        idle_hours,
                    );
                    crate::phase_telemetry::add(notice.counter(), Duration::ZERO);
                    let note = idle_strip_note(session.id, &stripped, idle_hours);
                    match self.store().record_automation_note(
                        crate::session_auto_close::NOTE_SENDER,
                        session.id,
                        &note,
                        Some(IDLE_STRIP_NOTE_FINGERPRINT),
                    ) {
                        Ok(_) => {
                            report.noted += 1;
                            crate::phase_telemetry::add(
                                "checkout_idle_strip_noted",
                                Duration::ZERO,
                            );
                        }
                        Err(error) => {
                            crate::phase_telemetry::add(
                                "checkout_idle_strip_note_failed",
                                Duration::ZERO,
                            );
                            crate::warn_unrecorded::<(), _>(
                                "leave the idle strip note",
                                Err(error),
                            );
                        }
                    }
                }
                IdleStrip::Refused(code) => {
                    note_idle_refusal(&mut report, code);
                    if BACKOFF_REFUSALS.contains(&code) {
                        newly_refused.insert(
                            session.id,
                            (session.last_activity_at, stored_refusal_time(code, now_ms)),
                        );
                    }
                    if code == "not_owned" || code == "preparation_not_configured" {
                        newly_handled.insert(session.id, session.last_activity_at);
                        if past_max_age {
                            newly_handled_max_age.insert(session.id, session.last_activity_at);
                        }
                    }
                    if code == "process_use_unknown" {
                        report.strip.process_use_unavailable = true;
                        report.strip.more_remaining = true;
                        break;
                    }
                }
            }
        }
        if !newly_refused.is_empty() || !cleared_refusals.is_empty() {
            crate::warn_unrecorded(
                "remember sessions the idle strip refused",
                self.update_meta_json(
                    IDLE_STRIP_REFUSED_KEY,
                    |stored: &mut BTreeMap<i64, (i64, i64)>| {
                        for id in &cleared_refusals {
                            stored.remove(id);
                        }
                        stored.extend(newly_refused.iter().map(|(id, seen)| (*id, *seen)));
                        stored.retain(|_, (_, at)| {
                            now_ms.saturating_sub(*at) < 8 * IDLE_STRIP_REFUSAL_BACKOFF_MS
                        });
                        while stored.len() > IDLE_STRIP_DONE_MAX {
                            stored.pop_first();
                        }
                    },
                ),
            );
        }
        crate::warn_unrecorded(
            "remember the idle strip's backlog",
            self.store_ref()
                .meta_set(IDLE_STRIP_BACKLOG_KEY, &report.idle_backlog.to_string())
                .map_err(|error| error.to_string()),
        );
        self.sample_kept_checkouts(&mut report, deadline);
        self.record_checkout_byte_estimate(&open, &report.samples, now_ms);
        if !newly_handled.is_empty() {
            crate::warn_unrecorded(
                "remember idle-stripped sessions",
                self.update_meta_json(IDLE_STRIP_DONE_KEY, |stored: &mut BTreeMap<i64, i64>| {
                    if memo_outdated {
                        stored.clear();
                    }
                    stored.extend(newly_handled.iter().map(|(id, at)| (*id, *at)));
                    while stored.len() > IDLE_STRIP_DONE_MAX {
                        stored.pop_first();
                    }
                }),
            );
            if !newly_handled_max_age.is_empty() {
                crate::warn_unrecorded(
                    "remember sessions idle-stripped at the artifact max age",
                    self.update_meta_json(
                        IDLE_STRIP_MAX_AGE_DONE_KEY,
                        |stored: &mut BTreeMap<i64, i64>| {
                            if memo_outdated {
                                stored.clear();
                            }
                            stored.extend(newly_handled_max_age.iter().map(|(id, at)| (*id, *at)));
                            while stored.len() > IDLE_STRIP_DONE_MAX {
                                stored.pop_first();
                            }
                        },
                    ),
                );
            }
            if memo_outdated {
                crate::warn_unrecorded(
                    "record the idle strip's coverage rules",
                    self.update_meta_json(IDLE_STRIP_RULES_KEY, |stored: &mut u32| {
                        *stored = IDLE_STRIP_RULES;
                    }),
                );
            }
        }
        if markers_changed {
            if newly_handled.is_empty() {
                // The memo was not rewritten above: set the old one aside.
                for key in [IDLE_STRIP_DONE_KEY, IDLE_STRIP_MAX_AGE_DONE_KEY] {
                    crate::warn_unrecorded(
                        "set aside the idle strip memo written under other venv markers",
                        self.update_meta_json(key, |stored: &mut BTreeMap<i64, i64>| {
                            stored.clear();
                        }),
                    );
                }
            }
            // Never after a failed tip read: the set is then incomplete.
            if effective.tip_read {
                crate::warn_unrecorded(
                    "record the venv markers the idle strip memo was written under",
                    self.update_meta_json(IDLE_STRIP_MARKERS_KEY, |stored: &mut Vec<String>| {
                        *stored = crate::auto_cleanup::venv_markers_record(&venv_markers);
                    }),
                );
            }
            // Refusals recorded under the old declarations no longer
            // hold; this pass's own stay.
            crate::warn_unrecorded(
                "set aside idle strip refusals made under other venv markers",
                self.update_meta_json(
                    IDLE_STRIP_REFUSED_KEY,
                    |stored: &mut BTreeMap<i64, (i64, i64)>| {
                        stored.retain(|id, _| newly_refused.contains_key(id));
                    },
                ),
            );
        }
        crate::phase_telemetry::attach(
            "checkout_idle_strip",
            serde_json::json!({
                "idle_after_hours": idle_hours,
                "artifact_max_age_hours": max_age_ms.map(|age| age / 3_600_000),
                "idle_sessions": idle.len(),
                "backlog": report.idle_backlog,
                "skipped_handled": report.skipped_handled,
                "skipped_backoff": report.skipped_backoff,
                "examined": report.strip.checkouts_examined,
                "checkouts_stripped": report.strip.checkouts_stripped,
                "directories_stripped": report.strip.directories_stripped,
                "noted": report.noted,
                "kept_recent_files": report.kept_recent_files,
                "kept_sampled": report.kept_sampled,
                "kept_not_declared_output": report.kept_not_declared,
                "by_kind": report.by_kind,
                "measure_ms": report.measure_ms,
                "memo_outdated": memo_outdated,
                "refused": report.strip.refused,
                "move_failed_causes": report.strip.move_failed_causes,
                "more_remaining": report.strip.more_remaining,
                "phase_ms": {
                    "discover": report.strip.discover_ms,
                    "prove": report.strip.prove_ms,
                    "move": report.strip.move_ms,
                },
            }),
        );
        report
    }
}
