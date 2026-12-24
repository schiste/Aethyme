//! Backfilling the lineage of managed-storage claims.

use super::*;

impl HostResourceCoordinator {
    pub(super) fn backfill_managed_storage_lineage(
        &mut self,
        request: &ManagedStorageClaimRequest,
        measured_bytes: u64,
        root_instance_id: &str,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
        })?;
        if claim.request != *request
            || claim.state != ManagedStorageClaimState::Charged
            || claim.measured_bytes != Some(measured_bytes)
        {
            return Err(managed_storage_refusal(
                "managed_storage_backfill_mismatch",
                "backfill requires the exact current charged claim and byte measurement",
            ));
        }
        if let Some(lineage) = load_managed_storage_lineage(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )? {
            if lineage.superseded_by_claim_id.is_some()
                || lineage
                    .root_instance_id
                    .as_deref()
                    .is_some_and(|known| known != root_instance_id)
            {
                return Err(managed_storage_refusal(
                    "managed_storage_backfill_stale",
                    "the claim is superseded or the root instance differs from its recorded lineage",
                ));
            }
            if lineage.root_instance_id.as_deref() != Some(root_instance_id) {
                tx.execute(
                    "UPDATE managed_storage_claim_lineage
                     SET root_instance_id=?4,baseline_bytes=?5,updated_at=?6
                     WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                    params![
                        request.repository,
                        request.filesystem_id,
                        request.claim_id,
                        root_instance_id,
                        managed_storage_i64("baseline_bytes", measured_bytes)?,
                        now
                    ],
                )?;
            }
        } else {
            let other: Option<String> = tx
                .query_row(
                    "SELECT claim_id FROM managed_storage_claims
                     WHERE repository=?1 AND filesystem_id=?2 AND materialization=?3
                       AND root_identity=?4 AND claim_id!=?5
                       AND state IN ('charged','cleanup_pending') LIMIT 1",
                    params![
                        request.repository,
                        request.filesystem_id,
                        request.materialization,
                        request.root_identity,
                        request.claim_id
                    ],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(other) = other {
                return Err(managed_storage_refusal(
                    "managed_storage_backfill_ambiguous",
                    &format!("another measured claim {other:?} names this root"),
                ));
            }
            tx.execute(
                "INSERT INTO managed_storage_claim_lineage
                 (repository,filesystem_id,claim_id,predecessor_claim_id,baseline_bytes,
                  root_instance_id,superseded_by_claim_id,updated_at)
                 VALUES (?1,?2,?3,NULL,?4,?5,NULL,?6)",
                params![
                    request.repository,
                    request.filesystem_id,
                    request.claim_id,
                    managed_storage_i64("baseline_bytes", measured_bytes)?,
                    root_instance_id,
                    now
                ],
            )?;
        }
        let claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed storage claim disappeared during lineage backfill".into(),
            )
        })?;
        tx.commit()?;
        Ok(claim)
    }
}
