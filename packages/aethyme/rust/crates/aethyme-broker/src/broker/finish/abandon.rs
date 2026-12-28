//! Finishing while abandoning unpushed work.

use super::*;

impl Broker {
    pub(in super::super) fn finish_with_abandon(
        &mut self,
        session_id: i64,
        options: FinishOptions,
        abandon_reason: Option<&str>,
    ) -> Result<FinishReport, BrokerOpError> {
        self.require_distillation(session_id, abandon_reason.is_some())?;
        let mut report = self.finish_with_options_inner(session_id, options, abandon_reason)?;
        if report.closed {
            self.note_session_scratch_closed(session_id);
        }
        // The snapshot is taken while the session is still open, because a
        // blocked finish needs it to explain what is held. Cleanup is what
        // actually removes the leases, so only a completed cleanup makes the
        // snapshot history; it must not then read "active ... released never"
        // (issue #141). Relabelled rather than dropped, because a handoff is
        // more useful when it records what the session owned.
        //
        // Closing alone deliberately does not qualify: `close` only sets the
        // session status, so a closed session still holds its leases -- and
        // saying otherwise would hide a real block on other sessions. A
        // verified terminal finish (`Closed` or `Cleaned`) releases them in
        // the transaction that closes the session, before any physical
        // cleanup (#358), so it qualifies too -- checked against the store,
        // not assumed from the status.
        let released_by_close = report.closed
            && matches!(report.status, FinishStatus::Closed | FinishStatus::Cleaned)
            && !self
                .store
                .has_unreleased_unexpired_lease_for_session_at(session_id, now_ms())?;
        if report.cleanup.completed || released_by_close {
            let released_at = now_ms();
            for lease in &mut report.leases_held {
                if lease.state == FinishLeaseState::Active {
                    lease.state = FinishLeaseState::Released;
                    lease.released_at.get_or_insert(released_at);
                }
            }
        }
        if report.closed && !report.cleanup.worktree_removed {
            let reclaim = {
                let _span = crate::phase_telemetry::span("finish_kept_worktree_artifact_reclaim");
                self.reclaim_closed_session_artifacts(session_id)
            };
            match reclaim {
                Ok(outcome) => {
                    report.cleanup.artifact_bytes_reclaimed = outcome.observed_logical_file_bytes;
                    if outcome.directories_reclaimed > 0 {
                        let count = outcome.directories_reclaimed;
                        let noun = if count == 1 {
                            "directory"
                        } else {
                            "directories"
                        };
                        report.warnings.push(format!(
                            "reclaimed build artifacts from {count} {noun} while retaining the worktree"
                        ));
                    }
                    if !outcome.complete {
                        report.warnings.push(
                            "build artifact reclaim was deferred; a later artifact sweep will retry it"
                                .into(),
                        );
                    }
                }
                Err(error) => report.warnings.push(format!(
                    "build artifact reclaim was skipped and left for GC: {error}"
                )),
            }
        }
        if report.closed
            && !report.cleanup.worktree_removed
            && !options.keep_worktree
            && Path::new(&report.worktree_path).is_dir()
        {
            // After the existing reclaim (which reports its bytes), strip what
            // catalogued regenerable directories remain into the trash, O(1)
            // each, under the lane's rules. A
            // refusal (a process such as the finishing shell still in the
            // checkout) leaves them for the retirement lane.
            match self.strip_checkout_at_finish(session_id) {
                Ok(count) if count > 0 => report.warnings.push(format!(
                    "moved {count} regenerable {} into the trash for paced deletion",
                    if count == 1 {
                        "directory"
                    } else {
                        "directories"
                    }
                )),
                Ok(_) | Err(_) => {}
            }
        }
        if report.closed {
            // Broker open only nibbles at an unfinished sweep; an agent that
            // is leaving pays the full budget to drain it instead.
            match self.continue_artifact_sweep_backlog() {
                Ok(Some(outcome)) if outcome.directories_reclaimed > 0 => {
                    report.warnings.push(format!(
                        "continued the build-artifact sweep: reclaimed {} director{} from idle or finished sessions{}",
                        outcome.directories_reclaimed,
                        if outcome.directories_reclaimed == 1 { "y" } else { "ies" },
                        if outcome.complete { "" } else { "; more remains for `aethyme broker gc sweep`" }
                    ));
                }
                Ok(_) => {}
                Err(error) => report.warnings.push(format!(
                    "the build-artifact sweep could not continue and is left for `aethyme broker gc sweep`: {error}"
                )),
            }
        }
        Ok(report)
    }

    /// Hold off submissions of this session while an explicit abandon closes
    /// it: whether a submit already runs, and otherwise the lock that keeps
    /// one from starting. Neither without an abandon.
    pub(super) fn claim_submission_for_abandon(
        &self,
        session_id: i64,
        abandon_reason: Option<&str>,
    ) -> Result<(bool, Option<crate::file_lock::ExclusiveFileLock>), BrokerOpError> {
        if abandon_reason.is_none() {
            return Ok((false, None));
        }
        match crate::file_lock::ExclusiveFileLock::for_submission(&self.main_root, session_id) {
            Ok(claim) => Ok((false, Some(claim))),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok((true, None)),
            Err(source) => Err(BrokerOpError::OperationIo {
                path: self.main_root.clone(),
                source,
            }),
        }
    }
}
