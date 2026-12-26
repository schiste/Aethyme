//! Submit a session and move its queue status.

use super::*;

impl BrokerStore {
    // ── merge queue ───────────────────────────────────────────────────

    /// Submit a session head. Idempotent per (session, head): resubmitting
    /// the same commit returns the existing entry.
    pub fn submit(
        &mut self,
        session_id: i64,
        head_commit: &str,
        base_commit: &str,
    ) -> Result<MergeQueueEntry, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO merge_queue (session_id, head_commit, base_commit, created_at,
                                      updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (session_id, head_commit) DO NOTHING",
            params![session_id, head_commit, base_commit, now],
        )?;
        if inserted > 0 {
            insert_event(
                &tx,
                now,
                "merge.submitted",
                Some(session_id),
                Some(&crate::events::merge_submitted_payload(head_commit)),
            )?;
        }
        tx.commit()?;
        let entry = self.conn.query_row(
            &format!("{MERGE_SELECT} WHERE session_id = ?1 AND head_commit = ?2"),
            params![session_id, head_commit],
            merge_from_row,
        )??;
        Ok(entry)
    }

    /// Transition a queue entry; emits the merge status event in the same
    /// transaction and stores updated details/merged tree when given. A
    /// generic transition clears any candidate from an earlier simulation.
    pub fn set_merge_status(
        &mut self,
        entry_id: i64,
        status: MergeStatus,
        merged_tree: Option<&str>,
        details_json: Option<&str>,
    ) -> Result<(), BrokerError> {
        self.set_merge_status_inner(entry_id, status, merged_tree, details_json, None, None)
    }

    /// Record the candidate and its verdict atomically, while keeping the
    /// legacy details projection unchanged for existing readers.
    pub(crate) fn set_merge_status_with_candidate(
        &mut self,
        entry_id: i64,
        status: MergeStatus,
        merged_tree: Option<&str>,
        details_json: Option<&str>,
        candidate: &crate::types::VerificationCandidate,
    ) -> Result<(), BrokerError> {
        self.set_merge_status_inner(
            entry_id,
            status,
            merged_tree,
            details_json,
            Some(candidate),
            None,
        )
    }

    pub(super) fn set_merge_status_inner(
        &mut self,
        entry_id: i64,
        status: MergeStatus,
        merged_tree: Option<&str>,
        details_json: Option<&str>,
        candidate: Option<&crate::types::VerificationCandidate>,
        simulation_base: Option<&str>,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let session_id: Option<i64> = tx
            .query_row(
                "SELECT session_id FROM merge_queue WHERE id = ?1",
                [entry_id],
                |row| row.get(0),
            )
            .optional()?;
        tx.execute(
            "UPDATE merge_queue
             SET status = ?2,
                 base_commit = COALESCE(?6, base_commit),
                 merged_tree = CASE WHEN ?6 IS NULL THEN COALESCE(?3, merged_tree) END,
                 details_json = CASE WHEN ?6 IS NULL THEN COALESCE(?4, details_json) END,
                 updated_at = ?5
             WHERE id = ?1",
            params![
                entry_id,
                status.as_str(),
                merged_tree,
                details_json,
                now,
                simulation_base
            ],
        )?;
        if let Some(candidate) = candidate {
            let inputs_json = serde_json::to_string(&candidate.inputs)
                .expect("serializing candidate input commit IDs cannot fail");
            tx.execute(
                "INSERT INTO verification_candidates (
                    queue_entry_id, base_commit, inputs_json, tree_id, commit_id
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (queue_entry_id) DO UPDATE SET
                    base_commit = excluded.base_commit,
                    inputs_json = excluded.inputs_json,
                    tree_id = excluded.tree_id,
                    commit_id = excluded.commit_id",
                params![
                    entry_id,
                    candidate.base,
                    inputs_json,
                    candidate.tree,
                    candidate.commit
                ],
            )?;
        } else {
            tx.execute(
                "DELETE FROM verification_candidates WHERE queue_entry_id = ?1",
                [entry_id],
            )?;
        }
        insert_event(
            &tx,
            now,
            &format!("merge.{}", status.as_str()),
            session_id,
            details_json,
        )?;
        tx.commit()?;
        Ok(())
    }
}
