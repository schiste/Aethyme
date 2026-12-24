//! Abandon and read review lifecycles.

use super::*;

impl BrokerStore {
    pub(crate) fn abandon_review_lifecycle(
        &mut self,
        lifecycle_id: i64,
        session_id: i64,
        reason_digest: &str,
        now: i64,
    ) -> Result<ReviewLifecycle, BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let lifecycle = tx.query_row(
            &format!("{REVIEW_LIFECYCLE_SELECT} WHERE id = ?1 AND active = 1"),
            [lifecycle_id],
            review_lifecycle_from_row,
        )??;
        let changed = tx.execute(
            "UPDATE review_lifecycles
             SET active = 0, abandoned_at = ?2, abandon_reason_digest = ?3,
                 generation = generation + 1, updated_at = ?2
             WHERE id = ?1 AND session_id = ?4 AND active = 1",
            params![lifecycle_id, now, reason_digest, session_id],
        )?;
        if changed != 1 {
            return Err(BrokerError::ReviewLifecycleIdentityConflict);
        }
        insert_event(
            &tx,
            now,
            crate::events::REVIEW_LIFECYCLE_ABANDONED,
            Some(session_id),
            Some(&crate::events::review_lifecycle_abandoned_payload(
                lifecycle_id,
                &lifecycle.repository,
                lifecycle.pr_number,
                reason_digest,
            )),
        )?;
        tx.commit()?;
        self.review_lifecycle_by_id(lifecycle_id)?
            .ok_or(BrokerError::ReviewLifecycleNotFound(session_id))
    }

    pub fn review_lifecycle_for_session(
        &self,
        session_id: i64,
    ) -> Result<Option<ReviewLifecycle>, BrokerError> {
        self.conn
            .query_row(
                &format!("{REVIEW_LIFECYCLE_SELECT} WHERE session_id = ?1 AND active = 1"),
                [session_id],
                review_lifecycle_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn review_lifecycle_for_pr(
        &self,
        repository: &str,
        pr_number: i64,
    ) -> Result<Option<ReviewLifecycle>, BrokerError> {
        self.conn
            .query_row(
                &format!(
                    "{REVIEW_LIFECYCLE_SELECT} WHERE repository = ?1 AND pr_number = ?2 AND active = 1"
                ),
                params![repository, pr_number],
                review_lifecycle_from_row,
            )
            .optional()?
            .transpose()
    }

    pub(in super::super) fn review_lifecycle_by_id(
        &self,
        id: i64,
    ) -> Result<Option<ReviewLifecycle>, BrokerError> {
        self.conn
            .query_row(
                &format!("{REVIEW_LIFECYCLE_SELECT} WHERE id = ?1"),
                [id],
                review_lifecycle_from_row,
            )
            .optional()?
            .transpose()
    }
}
