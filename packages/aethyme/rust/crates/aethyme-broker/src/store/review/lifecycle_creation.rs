//! Create and reassign review lifecycles.

use super::*;

impl BrokerStore {
    // ── review lifecycle ─────────────────────────────────────────────

    pub(crate) fn create_review_lifecycle(
        &mut self,
        lifecycle: &NewReviewLifecycle,
        now: i64,
    ) -> Result<(ReviewLifecycle, bool), BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                &format!("{REVIEW_LIFECYCLE_SELECT} WHERE session_id = ?1 AND active = 1"),
                [lifecycle.session_id],
                review_lifecycle_from_row,
            )
            .optional()?
            .transpose()?;
        if let Some(existing) = existing {
            let same = existing.repository == lifecycle.repository
                && existing.target_branch == lifecycle.target_branch
                && existing.pr_number == lifecycle.pr_number
                && existing.commit_sha == lifecycle.commit_sha;
            if !same {
                return Err(BrokerError::ReviewLifecycleIdentityConflict);
            }
            tx.execute(
                "INSERT INTO pr_watch_state (
                     target_branch, pr_number, activity_fingerprint, marker,
                     last_agent_session_id, updated_at
                 ) VALUES (?1, ?2, ?3, 'review_lifecycle', ?4, ?5)
                 ON CONFLICT(target_branch, pr_number) DO UPDATE SET
                     activity_fingerprint = excluded.activity_fingerprint,
                     marker = excluded.marker,
                     last_agent_session_id = excluded.last_agent_session_id,
                     updated_at = excluded.updated_at",
                params![
                    lifecycle.target_branch,
                    lifecycle.pr_number,
                    lifecycle.evidence_digest,
                    lifecycle.session_id,
                    now,
                ],
            )?;
            tx.commit()?;
            return Ok((existing, false));
        }
        let existing_pr = tx
            .query_row(
                &format!(
                    "{REVIEW_LIFECYCLE_SELECT} WHERE repository = ?1 AND pr_number = ?2 AND active = 1"
                ),
                params![lifecycle.repository, lifecycle.pr_number],
                review_lifecycle_from_row,
            )
            .optional()?
            .transpose()?;
        if let Some(existing) = existing_pr {
            return Err(BrokerError::ReviewLifecyclePrOwned {
                repository: existing.repository,
                pr_number: existing.pr_number,
                session_id: existing.session_id,
            });
        }
        tx.execute(
            "INSERT INTO review_lifecycles (
                 session_id, repository, target_branch, pr_number, commit_sha,
                 state, generation, evidence_digest, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'draft_opened', 0, ?6, ?7, ?7)",
            params![
                lifecycle.session_id,
                lifecycle.repository,
                lifecycle.target_branch,
                lifecycle.pr_number,
                lifecycle.commit_sha,
                lifecycle.evidence_digest,
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO pr_watch_state (
                 target_branch, pr_number, activity_fingerprint, marker,
                 last_agent_session_id, updated_at
             ) VALUES (?1, ?2, ?3, 'review_lifecycle', ?4, ?5)
             ON CONFLICT(target_branch, pr_number) DO UPDATE SET
                 activity_fingerprint = excluded.activity_fingerprint,
                 marker = excluded.marker,
                 last_agent_session_id = excluded.last_agent_session_id,
                 updated_at = excluded.updated_at",
            params![
                lifecycle.target_branch,
                lifecycle.pr_number,
                lifecycle.evidence_digest,
                lifecycle.session_id,
                now,
            ],
        )?;
        tx.execute(
            "INSERT INTO review_lifecycle_transitions (
                 lifecycle_id, from_state, to_state, commit_sha,
                 evidence_digest, created_at
             ) VALUES (?1, NULL, 'draft_opened', ?2, ?3, ?4)",
            params![id, lifecycle.commit_sha, lifecycle.evidence_digest, now],
        )?;
        tx.commit()?;
        Ok((
            self.review_lifecycle_by_id(id)?
                .expect("inserted review lifecycle should be readable"),
            true,
        ))
    }

    pub(crate) fn reassign_review_lifecycle(
        &mut self,
        lifecycle_id: i64,
        from_session_id: i64,
        to_session_id: i64,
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
             SET session_id = ?2, generation = generation + 1, updated_at = ?3
             WHERE id = ?1 AND session_id = ?4 AND active = 1",
            params![lifecycle_id, to_session_id, now, from_session_id],
        )?;
        if changed != 1 {
            return Err(BrokerError::ReviewLifecycleIdentityConflict);
        }
        tx.execute(
            "UPDATE pr_watch_state
             SET last_agent_session_id = ?1, updated_at = ?2
             WHERE target_branch = ?3 AND pr_number = ?4",
            params![
                to_session_id,
                now,
                lifecycle.target_branch,
                lifecycle.pr_number
            ],
        )?;
        insert_event(
            &tx,
            now,
            crate::events::REVIEW_LIFECYCLE_REASSIGNED,
            Some(to_session_id),
            Some(&crate::events::review_lifecycle_reassigned_payload(
                lifecycle_id,
                from_session_id,
                to_session_id,
                &lifecycle.repository,
                lifecycle.pr_number,
                reason_digest,
            )),
        )?;
        tx.commit()?;
        self.review_lifecycle_by_id(lifecycle_id)?
            .ok_or(BrokerError::ReviewLifecycleNotFound(to_session_id))
    }
}
