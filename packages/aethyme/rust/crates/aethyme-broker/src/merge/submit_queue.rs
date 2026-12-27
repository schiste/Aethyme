//! Queueing a submission and superseding older entries.

use super::*;

impl Broker {
    pub(super) fn submit_inner(
        &mut self,
        session_id: i64,
        cache_policy: crate::gates::CachePolicy,
        expected_head: Option<&str>,
        coordinator: Option<i64>,
    ) -> Result<SubmitOutcome, BrokerOpError> {
        // Refuse legacy and incomplete bindings before submission planning.
        // A fresh database may proceed, but its root is not created until the
        // non-root preflight has passed below.
        self.check_submission_root_before_planning()?;
        let session = self.store().session(session_id)?;
        // Keep ownership through simulation, the verdict and the shared
        // worktree notice. The optional CLI catch-up lock can time out.
        let _submission = self.submission_guard(session_id)?;

        // Recorded from the first step: lease auditing and planning can take
        // minutes on a busy repository, and a silent submit looks hung.
        let progress = crate::submit_progress::SubmitProgress::start(
            &self.main_root_path(),
            session_id,
            crate::gates::heartbeat_interval(),
        );
        let checkout = GitRepo::discover(Path::new(&session.worktree_path))?;
        let head = require_session_checkout_identity(&session, &checkout, None)?;
        // Compare-and-swap against the caller's commit at the point the head
        // is pinned; the identity re-check below keeps it pinned until the
        // queue entry records it.
        if let Some(expected) = expected_head
            && expected != head
        {
            return Err(BrokerOpError::CapturedHeadMoved {
                session_id,
                captured: expected.into(),
                actual: head.into_boxed_str(),
            });
        }
        // Most submissions on a repository that lands work through pull
        // requests arrive after the work has merged, and have nothing left to
        // verify. Learn that before the lease audit, which scans every live
        // session and is by far the largest fixed cost of a submit.
        progress.phase(crate::submit_progress::PHASE_CONTENT_CHECK);
        if let Some(empty) = self.content_empty_submission(&session, &head) {
            return self.submit_content_empty(&session, &checkout, &head, empty);
        }
        progress.phase("auditing lease ownership");
        let ownership = self.audit_submit_ownership(session_id)?;
        if !ownership.ok {
            return Err(BrokerOpError::OwnershipViolation {
                summary: ownership.failure_summary(),
                report: Box::new(ownership),
            });
        }
        // #42: where integration stood before the follows-main refresh below,
        // which a main-checkout session's gate selection must diff against.
        let pre_refresh = self.integration_tip();
        let base = self.submission_base()?.commit;
        // The base's gates judge this submission. Refuse an untrusted policy
        // before any queue row exists, so the refusal leaves no residue.
        self.require_trusted_policy_at_commit(&base, Some(session_id))?;

        // Provenance and replay planning are deterministic and ref-free. Run
        // them before creating a live queue row so a fail-closed ownership
        // decision cannot leave behind misleading `submitted` residue.
        // Keep the plan only as submit-invocation state: simulation rereads
        // the current session, base, and history inputs, reusing this plan only
        // when they still match and rebuilding it otherwise.
        // A coordinated `git replace` write can change provenance without
        // changing captured commit IDs. Submit holds no Git lane while it
        // plans and replays (other sessions' pushes, commits and fetches
        // must not queue behind minutes of planning): it reads the history
        // view here under a short shared hold, and the consumer proves it
        // unchanged under another before reusing the plan. Reuse is
        // optional: when the view cannot be read or proven, the consumer
        // builds the plan afresh.
        progress.phase("planning the submission");
        let history_view = capture_submission_plan_history_view(
            &self.main_root_path(),
            self.repo_handle(),
            self.store_ref(),
        );
        let plan = self
            .build_submission_plan(&session, &head, &base)
            .and_then(|plan| self.replay_submission_plan(&plan).map(|_| plan));
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.store().append_event(
                    crate::events::MERGE_SUBMISSION_PLANNING_FAILED,
                    Some(session_id),
                    Some(&crate::events::merge_submission_planning_failed_payload(
                        &head,
                        submission_planning_failure_class(&error),
                    )),
                )?;
                return Err(error);
            }
        };
        let prepared_plan = history_view.map(|history_view| PreparedSubmissionReuse {
            prepared: PreparedSubmissionPlan::new(&session, &head, &base, plan),
            history_view,
        });
        #[cfg(test)]
        self.observe_submission_plan_test_phase(
            crate::broker::SubmissionPlanTestPhase::PreflightPlanReady,
        );

        // Planning can be expensive. Refuse if the checkout changed identity
        // while it ran so a branch switch or new head cannot redirect the
        // queued submission away from the session snapshot.
        require_session_checkout_identity(&session, &checkout, Some(&head))?;

        // Root creation is an explicit submit side effect. Keep it after the
        // ownership, policy, provenance, replay, and checkout checks, and
        // before the queue row records this submission. No Git lane is held
        // here, so waiting for another checkout's lifecycle claim delays no
        // other session's Git write.
        let lifecycle_claim = self.claim_worktree_lifecycle()?;
        self.prepare_worktree_root_for_submission()?;
        let entry = self.store().submit(session_id, &head, &base)?;
        drop(lifecycle_claim);
        self.supersede_older_entries(session_id, entry.id)?;
        let mut outcome = self.simulate_and_gate_with_policy(
            entry.id,
            cache_policy,
            pre_refresh,
            Some(&progress),
            prepared_plan,
            coordinator,
        )?;
        outcome.lease_warnings = ownership.warned_leases;
        self.attach_overlap_changes(
            session_id,
            &ownership.changed_paths,
            &mut outcome.lease_warnings,
        );
        Ok(outcome)
    }

    pub(super) fn submission_guard(
        &self,
        session_id: i64,
    ) -> Result<crate::file_lock::ExclusiveFileLock, BrokerOpError> {
        crate::file_lock::ExclusiveFileLock::for_submission(self.main_root(), session_id).map_err(
            |source| {
                if source.kind() == std::io::ErrorKind::WouldBlock {
                    BrokerOpError::UnsafeSubmissionPlan {
                        session_id,
                        reason: "a submission is already running. Retry after it finishes".into(),
                    }
                } else {
                    BrokerOpError::OperationIo {
                        path: self.main_root_path(),
                        source,
                    }
                }
            },
        )
    }

    /// A new head supersedes this session's older in-flight entries: without
    /// this, a stale conflicted entry would be re-simulated (and re-announced)
    /// on every future promotion.
    pub(super) fn supersede_older_entries(
        &mut self,
        session_id: i64,
        current_entry_id: i64,
    ) -> Result<(), BrokerOpError> {
        let stale: Vec<i64> = self
            .store()
            .merge_queue()?
            .into_iter()
            .filter(|e| {
                e.session_id == session_id
                    && e.id != current_entry_id
                    && matches!(
                        e.status,
                        MergeStatus::Submitted
                            | MergeStatus::Simulating
                            | MergeStatus::Verified
                            | MergeStatus::Conflict
                            | MergeStatus::Rejected
                    )
            })
            .map(|e| e.id)
            .collect();
        for stale_id in stale {
            self.store()
                .set_merge_status(stale_id, MergeStatus::Superseded, None, None)?;
        }
        Ok(())
    }
}
