//! Review request and lifecycle projections.

use super::*;

pub(super) const REVIEW_REQUEST_SELECT: &str =
    "SELECT id, repository, pr_number, review_type, head_commit,
            requested_for_commit, base_commit, trigger, backend, state, detail,
            requested_at, completed_at, completed_for_commit, verdict,
            reviewer_provider, reviewer_model, updated_at
     FROM review_requests";

pub(super) fn review_request_from_row(row: &rusqlite::Row<'_>) -> RowResult<ReviewRequest> {
    let trigger: Option<String> = row.get(7)?;
    let state: String = row.get(9)?;
    let verdict: Option<String> = row.get(14)?;
    let reviewer_provider: Option<String> = row.get(15)?;
    let reviewer_model: Option<String> = row.get(16)?;
    Ok((|| {
        Ok(ReviewRequest {
            id: row.get(0)?,
            repository: row.get(1)?,
            pr_number: row.get(2)?,
            review_type: row.get(3)?,
            head_commit: row.get(4)?,
            requested_for_commit: row.get(5)?,
            base_commit: row.get(6)?,
            trigger: match trigger.as_deref() {
                None => None,
                Some(value) => Some(ReviewTrigger::parse(value).ok_or_else(|| {
                    BrokerError::InvalidEnumValue {
                        field: "review_requests.trigger",
                        value: value.to_string(),
                    }
                })?),
            },
            backend: row.get(8)?,
            state: ReviewRequestState::parse(&state).ok_or_else(|| {
                BrokerError::InvalidEnumValue {
                    field: "review_requests.state",
                    value: state.clone(),
                }
            })?,
            detail: row.get(10)?,
            requested_at: row.get(11)?,
            completed_at: row.get(12)?,
            completed_for_commit: row.get(13)?,
            verdict: match verdict.as_deref() {
                None => None,
                Some(value) => Some(ReviewVerdict::parse(value).ok_or_else(|| {
                    BrokerError::InvalidEnumValue {
                        field: "review_requests.verdict",
                        value: value.to_string(),
                    }
                })?),
            },
            reviewer: reviewer_provider.map(|provider| ReviewerIdentity {
                provider,
                model: reviewer_model,
            }),
            updated_at: row.get(17)?,
        })
    })())
}

pub(super) const REVIEW_LIFECYCLE_SELECT: &str =
    "SELECT id, session_id, queue_entry_id, repository, target_branch,
            pr_number, commit_sha, state, generation, evidence_digest,
            unlock_operation_id, active, abandoned_at, abandon_reason_digest,
            created_at, updated_at
     FROM review_lifecycles";

pub(super) fn review_lifecycle_from_row(row: &rusqlite::Row<'_>) -> RowResult<ReviewLifecycle> {
    let state: String = row.get(7)?;
    Ok((|| {
        Ok(ReviewLifecycle {
            id: row.get(0)?,
            session_id: row.get(1)?,
            queue_entry_id: row.get(2)?,
            repository: row.get(3)?,
            target_branch: row.get(4)?,
            pr_number: row.get(5)?,
            commit_sha: row.get(6)?,
            state: ReviewLifecycleState::parse(&state)?,
            generation: row.get(8)?,
            evidence_digest: row.get(9)?,
            unlock_operation_id: row.get(10)?,
            active: row.get::<_, i64>(11)? != 0,
            abandoned_at: row.get(12)?,
            abandon_reason_digest: row.get(13)?,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        })
    })())
}
