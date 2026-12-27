//! Unsolicited completions and waivers.

use super::*;

impl BrokerStore {
    /// Record a provider completion that arrived without an Aethyme request.
    ///
    /// The effective `head_commit` identity is the completed commit solely so
    /// a later request for that same head can reconcile into this row. Request
    /// fields remain null and the trigger is `unsolicited`; no provenance is
    /// invented to make the row look like a routed request.
    #[allow(clippy::too_many_arguments)]
    pub fn record_unsolicited_review_completion(
        &mut self,
        repository: &str,
        pr_number: i64,
        review_type: &str,
        completed_for_commit: &str,
        verdict: ReviewVerdict,
        reviewer_provider: &str,
        reviewer_model: Option<&str>,
        detail: Option<&str>,
        now: i64,
    ) -> Result<(ReviewRequest, bool), BrokerError> {
        let completed_for_commit = completed_for_commit.trim();
        let reviewer_provider = reviewer_provider.trim();
        let reviewer_model = reviewer_model
            .map(str::trim)
            .filter(|model| !model.is_empty());
        if completed_for_commit.is_empty() {
            return Err(BrokerError::InvalidEnumValue {
                field: "review_requests.completed_for_commit",
                value: "empty commit".into(),
            });
        }
        if reviewer_provider.is_empty() {
            return Err(BrokerError::InvalidEnumValue {
                field: "review_requests.reviewer_provider",
                value: "empty provider".into(),
            });
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                &format!(
                    "{REVIEW_REQUEST_SELECT} WHERE repository = ?1 AND pr_number = ?2
                       AND review_type = ?3 AND head_commit = ?4"
                ),
                params![repository, pr_number, review_type, completed_for_commit],
                review_request_from_row,
            )
            .optional()?
            .transpose()?;
        let (id, created) = match existing {
            Some(existing) => {
                tx.execute(
                    "UPDATE review_requests
                        SET state = 'satisfied', detail = ?2, completed_at = ?3,
                            completed_for_commit = ?4, verdict = ?5,
                            reviewer_provider = ?6, reviewer_model = ?7,
                            updated_at = ?3
                      WHERE id = ?1",
                    params![
                        existing.id,
                        detail,
                        now,
                        completed_for_commit,
                        verdict.label(),
                        reviewer_provider,
                        reviewer_model
                    ],
                )?;
                (existing.id, false)
            }
            None => {
                tx.execute(
                    "INSERT INTO review_requests (
                         repository, pr_number, review_type, head_commit,
                         requested_for_commit, base_commit, trigger, backend,
                         state, detail, requested_at, completed_at,
                         completed_for_commit, verdict, reviewer_provider,
                         reviewer_model, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, NULL, NULL, 'unsolicited',
                               'unsolicited', 'satisfied', ?5, NULL, ?6,
                               ?4, ?7, ?8, ?9, ?6)",
                    params![
                        repository,
                        pr_number,
                        review_type,
                        completed_for_commit,
                        detail,
                        now,
                        verdict.label(),
                        reviewer_provider,
                        reviewer_model
                    ],
                )?;
                (tx.last_insert_rowid(), true)
            }
        };
        tx.commit()?;
        let completed = self
            .review_request(id)?
            .expect("recorded review completion should be readable");
        Ok((completed, created))
    }

    /// Record that one dimension is excused at exactly this head.
    ///
    /// Creates the row when none exists, which is the difference between this
    /// and [`Self::set_review_request_state`] and the reason it is a separate
    /// method rather than a state argument. `review state` refuses to invent a
    /// row because it *reports* an outcome, and a report about a review nobody
    /// requested means the reporter and the router disagree. A waiver
    /// *decides*, and the dimension most worth excusing is precisely the one
    /// that never got requested -- a provider that refused on quota, a
    /// dispatch that never happened. Refusing there would leave the operator
    /// exactly where #172 found them.
    ///
    /// `backend` is the `waiver` sentinel, beside `record`, because no backend
    /// performed this and naming a real one would misattribute the decision to
    /// a reviewer.
    pub fn waive_review_request(
        &mut self,
        repository: &str,
        pr_number: i64,
        review_type: &str,
        head_commit: &str,
        detail: &str,
        now: i64,
    ) -> Result<ReviewRequest, BrokerError> {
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
        let id = match existing {
            Some(existing) => {
                tx.execute(
                    "UPDATE review_requests
                        SET state = 'waived', detail = ?2, updated_at = ?3
                      WHERE id = ?1",
                    params![existing.id, detail, now],
                )?;
                existing.id
            }
            None => {
                tx.execute(
                    "INSERT INTO review_requests (
                         repository, pr_number, review_type, head_commit,
                         requested_for_commit, base_commit, trigger, backend,
                         state, detail, requested_at, completed_at,
                         completed_for_commit, verdict, reviewer_provider,
                         reviewer_model, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, NULL, NULL, NULL, 'waiver',
                               'waived', ?5, NULL, NULL, NULL, NULL, NULL,
                               NULL, ?6)",
                    params![repository, pr_number, review_type, head_commit, detail, now],
                )?;
                tx.last_insert_rowid()
            }
        };
        tx.commit()?;
        Ok(self
            .review_request(id)?
            .expect("just-waived review request should be readable"))
    }
}
