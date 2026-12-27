//! Move a review lifecycle between states.

use super::*;

impl BrokerStore {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn transition_review_lifecycle(
        &mut self,
        id: i64,
        expected: ReviewLifecycleState,
        next: ReviewLifecycleState,
        queue_entry_id: Option<i64>,
        commit_sha: &str,
        evidence_digest: Option<&str>,
        operation_id: Option<i64>,
        now: i64,
    ) -> Result<ReviewLifecycle, BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE review_lifecycles
             SET queue_entry_id = ?2, commit_sha = ?3, state = ?4,
                 generation = generation + 1,
                 evidence_digest = COALESCE(?5, evidence_digest),
                 unlock_operation_id = CASE WHEN ?4 = 'validation_unlocked'
                                            THEN ?6 ELSE unlock_operation_id END,
                 updated_at = ?7
             WHERE id = ?1 AND state = ?8",
            params![
                id,
                queue_entry_id,
                commit_sha,
                next.as_str(),
                evidence_digest,
                operation_id,
                now,
                expected.as_str(),
            ],
        )?;
        if changed != 1 {
            let actual: Option<String> = tx
                .query_row(
                    "SELECT state FROM review_lifecycles WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            return Err(match actual {
                Some(actual) => BrokerError::ReviewLifecycleStateChanged {
                    id,
                    expected: expected.as_str().into(),
                    actual,
                },
                None => BrokerError::ReviewLifecycleNotFound(id),
            });
        }
        tx.execute(
            "INSERT INTO review_lifecycle_transitions (
                 lifecycle_id, from_state, to_state, commit_sha,
                 queue_entry_id, evidence_digest, operation_id, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                expected.as_str(),
                next.as_str(),
                commit_sha,
                queue_entry_id,
                evidence_digest,
                operation_id,
                now,
            ],
        )?;
        tx.commit()?;
        Ok(self
            .review_lifecycle_by_id(id)?
            .expect("transitioned review lifecycle should be readable"))
    }
}
