//! Set the state of a request and complete it.

use super::*;

impl BrokerStore {
    /// Move one request to a new state, recording why.
    pub fn set_review_request_state(
        &mut self,
        id: i64,
        state: ReviewRequestState,
        detail: Option<&str>,
        now: i64,
    ) -> Result<ReviewRequest, BrokerError> {
        if state == ReviewRequestState::Satisfied {
            return Err(BrokerError::InvalidEnumValue {
                field: "review_requests.satisfied",
                value: "completion facts are required; use complete_review_request".into(),
            });
        }
        let changed = self.conn.execute(
            "UPDATE review_requests
                SET state = ?2, detail = ?3, updated_at = ?4
              WHERE id = ?1",
            params![id, state.label(), detail, now],
        )?;
        if changed == 0 {
            return Err(BrokerError::InvalidEnumValue {
                field: "review_request_id",
                value: id.to_string(),
            });
        }
        Ok(self
            .review_request(id)?
            .expect("updated review request should be readable"))
    }

    /// Record the provider-owned facts for a completion of a requested row.
    ///
    /// Request facts are never rewritten here: the row id selects the request
    /// Aethyme recorded, while the provider supplies the completion commit,
    /// verdict, and identity. That separation is what lets a late result be
    /// attached to the head it actually reviewed.
    #[allow(clippy::too_many_arguments)]
    pub fn complete_review_request(
        &mut self,
        id: i64,
        completed_for_commit: &str,
        verdict: ReviewVerdict,
        reviewer_provider: &str,
        reviewer_model: Option<&str>,
        detail: Option<&str>,
        now: i64,
    ) -> Result<ReviewRequest, BrokerError> {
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
        let changed = self.conn.execute(
            "UPDATE review_requests
                SET state = 'satisfied', detail = ?2, completed_at = ?3,
                    completed_for_commit = ?4, verdict = ?5,
                    reviewer_provider = ?6, reviewer_model = ?7,
                    updated_at = ?3
              WHERE id = ?1",
            params![
                id,
                detail,
                now,
                completed_for_commit,
                verdict.label(),
                reviewer_provider,
                reviewer_model
            ],
        )?;
        if changed == 0 {
            return Err(BrokerError::InvalidEnumValue {
                field: "review_request_id",
                value: id.to_string(),
            });
        }
        Ok(self
            .review_request(id)?
            .expect("completed review request should be readable"))
    }
}
