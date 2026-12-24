//! Entry path exposures.

use super::*;

impl BrokerStore {
    // ── promoted entry path exposures ────────────────────────────────

    /// Exact durable exposure for one promoted queue entry.
    pub fn entry_path_exposure(
        &self,
        queue_entry_id: i64,
    ) -> Result<Option<EntryPathExposure>, BrokerError> {
        self.conn
            .query_row(
                &(ENTRY_PATH_EXPOSURE_SELECT.to_owned() + " WHERE queue_entry_id = ?1"),
                [queue_entry_id],
                entry_path_exposure_from_row,
            )
            .optional()?
            .transpose()
    }

    /// Oldest-first outstanding exposures, suitable for deterministic
    /// containment checks against one verified remote tip.
    pub fn outstanding_entry_path_exposures(&self) -> Result<Vec<EntryPathExposure>, BrokerError> {
        let mut statement = self.conn.prepare(&format!(
            "{ENTRY_PATH_EXPOSURE_SELECT} WHERE state = 'outstanding' ORDER BY id"
        ))?;
        let rows = statement.query_map([], entry_path_exposure_from_row)?;
        rows.map(|row| row?).collect()
    }

    /// Resolve exact entry exposures. Advisory resolution is deliberately
    /// separate because a published promotion can still intersect a live
    /// session lease.
    pub(crate) fn resolve_entry_path_exposures(
        &mut self,
        queue_entry_ids: &[i64],
        kind: EntryExposureResolutionKind,
        resolution_sha: &str,
        evidence: &str,
    ) -> Result<Vec<EntryPathExposure>, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let mut resolved_ids = Vec::new();
        for queue_entry_id in queue_entry_ids {
            let updated = tx.execute(
                "UPDATE entry_path_exposures
                 SET state = 'resolved', resolved_at = ?2, resolution_kind = ?3,
                     resolution_sha = ?4, resolution_evidence = ?5
                 WHERE queue_entry_id = ?1 AND state = 'outstanding'",
                params![queue_entry_id, now, kind.as_str(), resolution_sha, evidence],
            )?;
            if updated == 0 {
                continue;
            }
            resolved_ids.push(*queue_entry_id);
        }
        tx.commit()?;

        resolved_ids
            .into_iter()
            .filter_map(|queue_entry_id| self.entry_path_exposure(queue_entry_id).transpose())
            .collect()
    }

    /// Move one exact, reviewed publication exposure to an explicit terminal
    /// state. The identity and creation timestamp are rechecked so a plan
    /// cannot expire a row that has since been replaced or verified.
    pub(crate) fn expire_gc_publication_exposure(
        &mut self,
        candidate: &GcPublicationExposureExpiry,
    ) -> Result<bool, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let expired = tx.execute(
            "UPDATE entry_path_exposures
             SET state = 'expired', resolved_at = ?4, resolution_kind = 'expired',
                 resolution_sha = NULL, resolution_evidence = ?5
             WHERE id = ?1 AND queue_entry_id = ?2 AND created_at = ?3
               AND state = 'outstanding'",
            params![
                candidate.exposure_id,
                candidate.queue_entry_id,
                candidate.created_at,
                now,
                candidate.reason,
            ],
        )?;
        if expired == 0 {
            let already_expired: bool = tx.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM entry_path_exposures
                     WHERE id = ?1 AND queue_entry_id = ?2
                       AND created_at = ?3 AND state = 'expired'
                 )",
                params![
                    candidate.exposure_id,
                    candidate.queue_entry_id,
                    candidate.created_at
                ],
                |row| row.get(0),
            )?;
            tx.commit()?;
            return Ok(already_expired);
        }
        let payload = serde_json::json!({
            "exposure_id": candidate.exposure_id,
            "queue_entry_id": candidate.queue_entry_id,
            "created_at": candidate.created_at,
            "age_days": candidate.age_days,
            "reason": candidate.reason,
        })
        .to_string();
        insert_event(&tx, now, "exposure.expired", None, Some(&payload))?;
        tx.commit()?;
        Ok(true)
    }
}
