//! Running a guarded command and auditing what it changed.

use super::*;

impl Broker {
    pub(super) fn guarded_exec_with_runner<F>(
        &mut self,
        session_id: i64,
        command: &[String],
        record_receipt: bool,
        run: F,
    ) -> Result<(GuardedExecReport, Option<String>, Option<bool>), BrokerOpError>
    where
        F: FnOnce(
            &crate::types::Session,
            Option<crate::store::guarded_exec::HelperObservationTarget>,
            &mut Option<crate::file_lock::artifact_use::ArtifactUseProducer>,
            &mut dyn FnMut(GuardedExecDispatchEvent),
        ) -> Result<GuardedCommandResult, BrokerOpError>,
    {
        if command.is_empty() {
            return Err(BrokerOpError::MissingExecCommand);
        }
        let precheck_started = std::time::Instant::now();
        // Global implicit leases and overlap classification are diagnostic
        // snapshots maintained by explicit refresh/submit paths. Guarded
        // authorization below reads current explicit leases, applies current
        // holder policy, and checks the foreign-file snapshot directly. Avoid
        // rescanning every live checkout here; leave the refresh timestamp
        // unchanged so it continues to describe the diagnostic snapshot.
        let (session, checkout) = {
            let _span = crate::phase_telemetry::span("exec_precheck_session");
            let session = self.store.session(session_id)?;
            let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
            (session, checkout)
        };
        let census = crate::phase_telemetry::span("exec_precheck_census");
        let (mut before_dirty, before_untracked) = checkout.dirty_and_untracked_paths()?;
        before_dirty.sort();
        before_dirty.dedup();
        let before_untracked = before_untracked
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        let before_identities = snapshot_path_identities(checkout.root(), &before_dirty)?;
        drop(census);

        let receipt = crate::phase_telemetry::span("exec_precheck_receipt");
        let receipt_id = if record_receipt {
            Some(self.store.begin_guarded_exec_receipt(session_id)?)
        } else {
            None
        };
        let observation = receipt_id
            .as_deref()
            .map(|id| self.store.helper_observation_target(session_id, id))
            .transpose()?
            .flatten();
        drop(receipt);
        let artifact_admission = crate::phase_telemetry::span("exec_precheck_artifact_use");
        let mut artifact_use = match crate::file_lock::artifact_use::begin_artifact_use(
            self.main_root(),
            checkout.root(),
            session_id,
            &crate::file_lock::artifact_use::invocation_id("guarded-exec", session_id),
        ) {
            Ok(crate::file_lock::artifact_use::ArtifactUseAdmission::Admitted(producer)) => {
                Some(*producer)
            }
            Ok(crate::file_lock::artifact_use::ArtifactUseAdmission::ProtocolUnavailable) => None,
            Err(source) => {
                if let Some(receipt_id) = receipt_id.as_deref() {
                    crate::warn_unrecorded(
                        "mark guarded exec not started after artifact admission failure",
                        self.store
                            .mark_guarded_exec_not_started(session_id, receipt_id),
                    );
                }
                return Err(crate::BrokerError::Io {
                    path: checkout.root().to_path_buf(),
                    source,
                }
                .into());
            }
        };
        drop(artifact_admission);
        let mut pending_not_started_dispatch = false;
        let mut terminal_dispatch_recorded = false;
        let precheck_ms = precheck_started.elapsed().as_millis() as u64;
        let execution_started = std::time::Instant::now();
        let run_result = {
            let mut dispatch = |event| {
                match event {
                    GuardedExecDispatchEvent::NotStarted => {
                        pending_not_started_dispatch = true;
                        return;
                    }
                    GuardedExecDispatchEvent::Started
                    | GuardedExecDispatchEvent::OutcomeUnknown(_) => {
                        pending_not_started_dispatch = false;
                    }
                }
                let Some(receipt_id) = receipt_id.as_deref() else {
                    return;
                };
                let result = match event {
                    GuardedExecDispatchEvent::NotStarted => {
                        unreachable!("not-started dispatch returns before receipt persistence")
                    }
                    GuardedExecDispatchEvent::Started => {
                        self.store.mark_guarded_exec_running(session_id, receipt_id)
                    }
                    GuardedExecDispatchEvent::OutcomeUnknown(cleanup) => self
                        .store
                        .mark_guarded_exec_outcome_unknown(session_id, receipt_id, cleanup),
                };
                match result {
                    Ok(()) => {
                        if matches!(event, GuardedExecDispatchEvent::OutcomeUnknown(_)) {
                            terminal_dispatch_recorded = true;
                        }
                    }
                    Err(error) => crate::warn_unrecorded(
                        "persist guarded exec dispatch status",
                        Err::<(), _>(error),
                    ),
                }
            };
            run(&session, observation, &mut artifact_use, &mut dispatch)
        };
        let execution_ms = execution_started.elapsed().as_millis() as u64;
        let audit_started = std::time::Instant::now();
        let status = match run_result {
            Ok(status) => status,
            Err(error) => {
                let known_not_started =
                    pending_not_started_dispatch && matches!(&error, BrokerOpError::Spawn { .. });
                if known_not_started
                    && let Some(producer) = artifact_use.as_mut()
                    && producer.is_pre_dispatch()
                {
                    crate::warn_unrecorded(
                        "clear guarded exec artifact-use marker after confirmed no-start",
                        producer.finish_not_started(),
                    );
                }
                if let Some(receipt_id) = receipt_id.as_deref()
                    && !terminal_dispatch_recorded
                {
                    let result = if known_not_started {
                        self.store
                            .mark_guarded_exec_not_started(session_id, receipt_id)
                    } else {
                        self.store
                            .mark_guarded_exec_outcome_unknown(session_id, receipt_id, "unknown")
                    };
                    if let Err(persist_error) = result {
                        crate::warn_unrecorded(
                            "persist guarded exec dispatch status",
                            Err::<(), _>(persist_error),
                        );
                        if known_not_started {
                            crate::warn_unrecorded(
                                "persist guarded exec unknown outcome",
                                self.store.mark_guarded_exec_outcome_unknown(
                                    session_id, receipt_id, "unknown",
                                ),
                            );
                        }
                    }
                }
                return Err(error);
            }
        };

        let receipt_outcome = crate::phase_telemetry::span("exec_postcheck_receipt");
        if let Some(receipt_id) = receipt_id.as_deref() {
            if status.command_started {
                let command_outcome = if status.timed_out {
                    "timed_out"
                } else if status.succeeded {
                    "succeeded"
                } else {
                    "failed"
                };
                crate::warn_unrecorded(
                    "persist guarded exec command outcome",
                    self.store.complete_guarded_exec_command(
                        session_id,
                        receipt_id,
                        command_outcome,
                        status.exit_code,
                        status.process_group_cleanup,
                    ),
                );
            } else {
                crate::warn_unrecorded(
                    "persist guarded exec unconfirmed dispatch outcome",
                    self.store.mark_guarded_exec_outcome_unknown(
                        session_id,
                        receipt_id,
                        status.process_group_cleanup,
                    ),
                );
            }
        }
        drop(receipt_outcome);

        let census = crate::phase_telemetry::span("exec_postcheck_census");
        let (mut after_dirty, after_untracked) = checkout.dirty_and_untracked_paths()?;
        after_dirty.sort();
        after_dirty.dedup();
        let before_set: std::collections::BTreeSet<String> = before_dirty.iter().cloned().collect();
        let newly_dirty_paths: Vec<String> = after_dirty
            .iter()
            .filter(|path| !before_set.contains(*path))
            .cloned()
            .collect();
        let mut new_untracked_paths = after_untracked
            .into_iter()
            .filter(|path| !before_untracked.contains(path))
            .collect::<Vec<_>>();
        new_untracked_paths.sort();
        new_untracked_paths.dedup();
        let modified_preexisting_dirty_paths: Vec<String> = before_dirty
            .iter()
            .filter_map(|path| {
                let before = before_identities.get(path)?;
                match working_path_identity(checkout.root(), path) {
                    Ok(after) if &after != before => Some(Ok(path.clone())),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .collect::<Result<_, BrokerOpError>>()?;
        let mut touched = newly_dirty_paths.clone();
        touched.extend(modified_preexisting_dirty_paths.iter().cloned());
        touched.sort();
        touched.dedup();
        drop(census);
        let ownership_audit = crate::phase_telemetry::span("exec_postcheck_audit");
        let audit = self.audit_paths(
            session_id,
            "GUARDED_EXEC_BEFORE",
            "GUARDED_EXEC_AFTER",
            touched.clone(),
            false,
            false,
        )?;
        if let Some(receipt_id) = receipt_id.as_deref() {
            crate::warn_unrecorded(
                "persist guarded exec ownership audit",
                self.store.finish_guarded_exec_audit(
                    session_id,
                    receipt_id,
                    if audit.ok { "passed" } else { "failed" },
                ),
            );
        }
        drop(ownership_audit);
        let command_success = status.succeeded;
        let ok = command_success && audit.ok;
        let mut warned_leases = audit.warned_leases;
        {
            let _span = crate::phase_telemetry::span("exec_postcheck_overlap_changes");
            self.attach_overlap_changes(session_id, &touched, &mut warned_leases);
        }
        let postcheck_ms = audit_started.elapsed().as_millis() as u64;
        // Also as spans, so a command that wraps guarded exec without naming
        // these phases itself (`broker commit`, preparation) records them.
        // A command that does name them (`broker exec`) keeps its own values.
        for (name, elapsed_ms) in [
            ("precheck", precheck_ms),
            ("command_and_supervision", execution_ms),
            ("postcheck", postcheck_ms),
        ] {
            crate::phase_telemetry::add(name, std::time::Duration::from_millis(elapsed_ms));
        }
        let phase_timings_ms = std::collections::BTreeMap::from([
            ("precheck".to_string(), precheck_ms),
            ("command_and_supervision".to_string(), execution_ms),
            ("postcheck".to_string(), postcheck_ms),
        ]);
        let report = GuardedExecReport {
            session_id,
            phase_timings_ms,
            command: command.to_vec(),
            exit_code: status.exit_code,
            command_success,
            command_timed_out: status.timed_out,
            ownership_ok: audit.ok,
            conflicting_leases: Vec::new(),
            warned_leases,
            before_dirty_paths: before_dirty,
            after_dirty_paths: after_dirty,
            newly_dirty_paths,
            new_untracked_paths,
            modified_preexisting_dirty_paths,
            touched_paths: touched,
            outside_lease_paths: audit.missing_lease_paths,
            foreign_paths: audit.foreign_paths,
            ok,
        };
        if !report.outside_lease_paths.is_empty() {
            self.store.append_event(
                crate::events::GUARD_OUT_OF_LEASE_WRITE,
                Some(session_id),
                Some(&crate::events::guard_paths_payload(
                    &report.outside_lease_paths,
                )),
            )?;
        }
        if !report.new_untracked_paths.is_empty() {
            self.store.append_event(
                crate::events::GUARD_UNTRACKED_ARTIFACT,
                Some(session_id),
                Some(&crate::events::guard_paths_payload(
                    &report.new_untracked_paths,
                )),
            )?;
        }
        Ok((report, receipt_id, status.command_started.then_some(true)))
    }
}
