//! Record promotions and supersessions.

use super::*;

impl BrokerStore {
    /// Mark one verified queue entry promoted and advance its session's
    /// accepted contribution checkpoint in the same SQLite transaction.
    pub fn record_merge_promotion(
        &mut self,
        entry_id: i64,
        integration_commit: &str,
        integration_ref: &str,
        promoted_paths: &[String],
        details_json: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let entry = tx
            .query_row(
                "SELECT session_id, head_commit, merged_tree
                 FROM merge_queue WHERE id = ?1 AND status = 'verified'",
                [entry_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((session_id, session_head, Some(integration_tree))) = entry else {
            return Err(BrokerError::SessionNotFound(entry_id));
        };
        tx.execute(
            "UPDATE merge_queue
             SET status = 'promoted', details_json = ?2, updated_at = ?3
             WHERE id = ?1",
            params![entry_id, details_json, now],
        )?;
        let mut paths = promoted_paths.to_vec();
        paths.sort();
        paths.dedup();
        let paths_json =
            serde_json::to_string(&paths).expect("serializing exposure paths cannot fail");
        tx.execute(
            "INSERT INTO entry_path_exposures (
                 queue_entry_id, promotion_sha, paths_json, created_at, state
             ) VALUES (?1, ?2, ?3, ?4, 'outstanding')",
            params![entry_id, integration_commit, paths_json, now],
        )?;
        Self::record_promotion_representation(
            &tx,
            session_id,
            &session_head,
            integration_commit,
            integration_ref,
            &paths,
            now,
        )?;
        update_accepted_checkpoint(
            &tx,
            session_id,
            &session_head,
            integration_commit,
            &integration_tree,
            entry_id,
            now,
        )?;
        insert_event(
            &tx,
            now,
            "merge.promoted",
            Some(session_id),
            Some(details_json),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Record the exact rewritten landing produced by broker promotion.
    ///
    /// Promotion changes the commit identity even though the merged tree is
    /// the verified session contribution. The representation ledger preserves
    /// that relationship for cleanup, where ancestry alone cannot prove a
    /// single-parent rewrite landed.
    pub(in super::super) fn record_promotion_representation(
        tx: &Transaction<'_>,
        session_id: i64,
        session_head: &str,
        integration_commit: &str,
        integration_ref: &str,
        promoted_paths: &[String],
        now: i64,
    ) -> Result<(), BrokerError> {
        let mut paths = promoted_paths.to_vec();
        paths.sort();
        paths.dedup();
        let paths_json =
            serde_json::to_string(&paths).expect("serializing representation paths cannot fail");
        let evidence = format!(
            "broker promotion landed session head {session_head} as {integration_commit} on {integration_ref}"
        );
        // A promotion records the local integration landing, which carries no
        // pull request. A row already naming a PR merge is the stronger claim:
        // the integration commit is not an ancestor of the default branch, so
        // overwriting one with the other turns a session that demonstrably
        // landed upstream into unproven provenance and blocks its cleanup. The
        // guard is on the UPDATE rather than the INSERT because the first
        // writer may legitimately be either lane.
        tx.execute(
            "INSERT INTO session_representations (
                 session_id, session_head, representing_commit, representing_ref,
                 discovery, pr_number, paths_json, evidence, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8)
             ON CONFLICT(session_id, session_head) DO UPDATE SET
                 representing_commit = excluded.representing_commit,
                 representing_ref = excluded.representing_ref,
                 discovery = excluded.discovery,
                 pr_number = excluded.pr_number,
                 paths_json = excluded.paths_json,
                 evidence = excluded.evidence,
                 created_at = excluded.created_at
             WHERE session_representations.pr_number IS NULL",
            params![
                session_id,
                session_head,
                integration_commit,
                integration_ref,
                RepresentationDiscovery::MergeTime.as_str(),
                paths_json,
                evidence,
                now,
            ],
        )?;
        Ok(())
    }

    /// Record group-only evidence without replacing a verdict another
    /// individual submit may already have recorded for the same head.
    pub(crate) fn record_queued_batch_supersession(
        &mut self,
        entry_id: i64,
        session_id: i64,
        details_json: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE merge_queue
             SET status = 'superseded', details_json = ?3, updated_at = ?4
             WHERE id = ?1 AND session_id = ?2 AND status = 'simulating'",
            params![entry_id, session_id, details_json, now],
        )?;
        if changed != 0 {
            tx.execute(
                "DELETE FROM verification_candidates WHERE queue_entry_id = ?1",
                [entry_id],
            )?;
            insert_event(
                &tx,
                now,
                "merge.superseded",
                Some(session_id),
                Some(details_json),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Mark one simulated queue entry superseded because normalized replay
    /// proved it content-empty, and advance its session's accepted
    /// contribution checkpoint in the same SQLite transaction.
    pub fn record_content_empty_supersession(
        &mut self,
        entry_id: i64,
        integration_commit: &str,
        integration_tree: &str,
        details_json: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let entry = tx
            .query_row(
                "SELECT session_id, head_commit
                 FROM merge_queue WHERE id = ?1 AND status = 'simulating'",
                [entry_id],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let Some((session_id, session_head)) = entry else {
            return Err(BrokerError::SessionNotFound(entry_id));
        };
        tx.execute(
            "UPDATE merge_queue
             SET status = 'superseded', merged_tree = ?2,
                 details_json = ?3, updated_at = ?4
             WHERE id = ?1",
            params![entry_id, integration_tree, details_json, now],
        )?;
        update_accepted_checkpoint(
            &tx,
            session_id,
            &session_head,
            integration_commit,
            integration_tree,
            entry_id,
            now,
        )?;
        insert_event(
            &tx,
            now,
            "merge.superseded",
            Some(session_id),
            Some(details_json),
        )?;
        tx.commit()?;
        Ok(())
    }
}
