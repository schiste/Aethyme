//! Record and read review requests.

use super::*;

impl BrokerStore {
    // ── review router ledger ─────────────────────────────────────────

    /// Record that the router asked for one review, or return the request that
    /// already exists for this exact (repository, pull request, dimension,
    /// head).
    ///
    /// The boolean says whether this call created the row. That is the whole
    /// point of the method: an executor that crashed between recording a
    /// request and starting the reviewer re-runs, sees `false`, and knows not
    /// to spawn a second one. Callers that treat a duplicate as an error would
    /// turn every crash into a stuck pull request.
    #[allow(clippy::too_many_arguments)]
    pub fn record_review_request(
        &mut self,
        repository: &str,
        pr_number: i64,
        review_type: &str,
        head_commit: &str,
        base_commit: Option<&str>,
        backend: &str,
        now: i64,
    ) -> Result<(ReviewRequest, bool), BrokerError> {
        self.record_review_request_with_trigger(
            repository,
            pr_number,
            review_type,
            head_commit,
            base_commit,
            backend,
            Some(ReviewTrigger::Manual),
            now,
        )
    }

    /// Record a request and the lifecycle trigger that caused it.
    ///
    /// The compatibility wrapper above treats a direct store call as an
    /// explicit/manual request. The router uses this method so the trigger it
    /// derived from the provider observation is persisted before any backend
    /// is invoked.
    #[allow(clippy::too_many_arguments)]
    pub fn record_review_request_with_trigger(
        &mut self,
        repository: &str,
        pr_number: i64,
        review_type: &str,
        head_commit: &str,
        base_commit: Option<&str>,
        backend: &str,
        trigger: Option<ReviewTrigger>,
        now: i64,
    ) -> Result<(ReviewRequest, bool), BrokerError> {
        let trigger = trigger.map(ReviewTrigger::as_str);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                &format!(
                    "{REVIEW_REQUEST_SELECT} WHERE repository = ?1 AND pr_number = ?2
                       AND review_type = ?3 AND head_commit = ?4"
                ),
                params![repository, pr_number, review_type, head_commit],
                review_request_from_row,
            )
            .optional()?
            .transpose()?;
        if let Some(existing) = existing {
            // A provider may finish before the router records its request.
            // Fill only Aethyme-owned request facts in that case; completion
            // facts belong to the provider and must survive reconciliation.
            if existing.requested_for_commit.is_none()
                && existing.state != ReviewRequestState::Waived
            {
                tx.execute(
                    "UPDATE review_requests
                        SET requested_for_commit = ?2, base_commit = ?3,
                            trigger = ?4, backend = ?5, requested_at = ?6,
                            updated_at = ?6
                      WHERE id = ?1",
                    params![existing.id, head_commit, base_commit, trigger, backend, now],
                )?;
                tx.commit()?;
                let reconciled = self
                    .review_request(existing.id)?
                    .expect("reconciled review request should be readable");
                return Ok((reconciled, false));
            }
            // A revivable row is one nobody was ever asked about -- a `gh` call
            // that failed, an executor that died before the handoff. Reusing it
            // is the only way past the unique index, and without it that single
            // failure would settle the dimension for this head forever. The row
            // is reset rather than duplicated so the ledger keeps one line per
            // review, and `backend` is refreshed because policy may have moved
            // since the attempt.
            if !existing.state.is_revivable() {
                return Ok((existing, false));
            }
            tx.execute(
                "UPDATE review_requests
                    SET state = 'requested', detail = NULL, backend = ?2,
                        requested_for_commit = ?3, base_commit = ?4,
                        trigger = ?5, requested_at = ?6,
                        completed_at = NULL, completed_for_commit = NULL,
                        verdict = NULL, reviewer_provider = NULL,
                        reviewer_model = NULL, updated_at = ?6
                  WHERE id = ?1",
                params![existing.id, backend, head_commit, base_commit, trigger, now],
            )?;
            tx.commit()?;
            let revived = self
                .review_request(existing.id)?
                .expect("just-revived review request should be readable");
            return Ok((revived, true));
        }
        tx.execute(
            "INSERT INTO review_requests (
                 repository, pr_number, review_type, head_commit,
                 requested_for_commit, base_commit, trigger, backend, state,
                 detail, requested_at, completed_at, completed_for_commit,
                 verdict, reviewer_provider, reviewer_model, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?4, ?7, ?8, ?5, 'requested', NULL,
                       ?6, NULL, NULL, NULL, NULL, NULL, ?6)",
            params![
                repository,
                pr_number,
                review_type,
                head_commit,
                backend,
                now,
                base_commit,
                trigger
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        let created = self
            .review_request(id)?
            .expect("just-inserted review request should be readable");
        Ok((created, true))
    }

    pub fn review_request(&self, id: i64) -> Result<Option<ReviewRequest>, BrokerError> {
        self.conn
            .query_row(
                &format!("{REVIEW_REQUEST_SELECT} WHERE id = ?1"),
                [id],
                review_request_from_row,
            )
            .optional()?
            .transpose()
    }
}
