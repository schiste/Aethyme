//! Settling the session's own rescue rows.

use super::*;

impl Broker {
    /// Settle the session's own `outcome_unknown` rescue pushes from
    /// `ls-remote` of their exact ref, before the close path asks whether an
    /// operation of the session is unresolved. Without it a dead session's
    /// ambiguous rescue would keep it open forever: other sessions skip the
    /// row and nothing else retries it. Returns how many rows settled. The
    /// read is the one admission performs; a remote that does not answer
    /// leaves the row unknown.
    pub(crate) fn settle_own_rescue_rows(
        &mut self,
        session_id: i64,
        deadline: Option<std::time::Instant>,
    ) -> usize {
        let Ok(target) = self.repo_handle().resolve_remote_target("origin", None) else {
            return 0;
        };
        let Ok(rows) = self
            .store_ref()
            .unresolved_coordinated_operations(&target.coordination_key)
        else {
            return 0;
        };
        let rows = rows
            .into_iter()
            .filter(|operation| {
                operation.session_id == session_id
                    && operation.status == OperationStatus::OutcomeUnknown
                    && own_rescue_ref(operation).is_some()
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return 0;
        }
        let _span = crate::phase_telemetry::span("session_rescue_settle");
        let mut settled = 0;
        for operation in rows {
            let left = deadline
                .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()));
            if left.is_some_and(|left| left < Duration::from_secs(1)) {
                break;
            }
            let budget = left.map_or(Duration::from_secs(15), |left| {
                left.min(Duration::from_secs(15))
            });
            let admission = AdmissionDeadline::start_with_budget(Some(budget));
            if try_reconcile_session_push(self, &operation, admission).unwrap_or(false) {
                settled += 1;
                crate::phase_telemetry::add("session_rescue_row_settled", Duration::ZERO);
            }
        }
        settled
    }

    pub fn run_coordinated_operation(
        &mut self,
        request: CoordinatedCommand,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        self.run_coordinated_operation_with_wait(request, QueueWait::Forever)
    }

    /// As [`Self::run_coordinated_operation`], but bounding how long the caller
    /// is willing to queue for the repository write lock.
    pub fn run_coordinated_operation_with_wait(
        &mut self,
        request: CoordinatedCommand,
        queue_wait: QueueWait,
    ) -> Result<CoordinatedOperationReport, BrokerOpError> {
        let session = self.store().session(request.session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id: session.id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        if let Some(requested) = request.repository.as_deref() {
            refuse_session_repository_mismatch(
                session.id,
                Path::new(&session.worktree_path),
                requested,
            )?;
        }
        let should_cleanup_after_merge = request.provider == OperationProvider::Github
            && is_github_pull_request_merge(&request.args);
        let session_id = request.session_id;
        let repository = request.repository.clone();
        let mut report = self.run_coordinated_operation_at_with_hooks(
            request,
            Path::new(&session.worktree_path),
            queue_wait,
            || Ok(()),
            |_, _| Ok(None),
        )?;
        if report.ok() {
            self.note_session_branch_push(&session, &report);
        }
        if report.ok() && should_cleanup_after_merge {
            report.post_merge_cleanup = Some(
                self.cleanup_after_github_pull_request_merge(session_id, repository.as_deref()),
            );
            // The cleanup above fetches the upstream first, so the default
            // branch now carries the merge and the landing is findable. A
            // squash rewrites the SHA, so without this the session's own work
            // would look unsubmitted forever (#152).
            report.representing_commit = self.note_merge_time_representation(session_id, None);
            self.mark_queue_landed_after_merge(session_id);
        }
        Ok(report)
    }

    /// Nothing promotes a session's queue rows in a repository that does not
    /// promote, so the merge just fetched is what makes them terminal: once
    /// the default branch holds the session's work, its verified rows become
    /// `externally_landed` and retention can prune them. Best effort: a
    /// failure leaves the rows verified and is reported on stderr.
    fn mark_queue_landed_after_merge(&mut self, session_id: i64) {
        let Ok(session) = self.store().session(session_id) else {
            return;
        };
        let Some(head) = self.repo_handle().resolve_ref(&session.branch) else {
            return;
        };
        match self.default_branch_landing(&head, None, &[]) {
            Ok(Some(landing)) => crate::warn_unrecorded(
                "mark the merged session's queue entries landed",
                self.mark_landed_queue_entries(session_id, &head, &landing),
            ),
            Ok(None) => {}
            Err(error) => crate::warn_unrecorded::<(), _>(
                "check where the merged session's work landed",
                Err(error),
            ),
        }
    }
}
