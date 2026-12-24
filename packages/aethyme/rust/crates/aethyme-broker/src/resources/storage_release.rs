//! Releasing a managed-storage claim.

use super::*;

impl HostResourceCoordinator {
    /// Drop a charge only after complete no-follow removal of its exact root.
    #[allow(
        dead_code,
        reason = "managed preparation cleanup consumer remains disabled pending ownership qualification"
    )]
    pub(crate) fn release_managed_storage_claim(
        &mut self,
        receipt: &VerifiedManagedStorageRemoval,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut claim = load_managed_storage_claim(
            &tx,
            &receipt.repository,
            &receipt.filesystem_id,
            &receipt.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
        })?;
        if claim.request.root_identity != receipt.root_identity {
            return Err(managed_storage_refusal(
                "managed_storage_root_mismatch",
                "removal receipt does not match the claim root",
            ));
        }
        let mut child_lineage = load_managed_storage_lineage(
            &tx,
            &receipt.repository,
            &receipt.filesystem_id,
            &receipt.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_lineage_missing",
                "release requires pinned lineage for the exact root instance",
            )
        })?;
        if child_lineage.root_instance_id.as_deref() != Some(receipt.root_instance_id.as_str()) {
            return Err(managed_storage_refusal(
                "managed_storage_root_instance_mismatch",
                "removal receipt does not match the root instance recorded for this claim",
            ));
        }
        if claim.state == ManagedStorageClaimState::Released {
            let previous: Option<String> = tx.query_row(
                "SELECT release_receipt_digest FROM managed_storage_claims
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![receipt.repository, receipt.filesystem_id, receipt.claim_id],
                |row| row.get(0),
            )?;
            if previous.as_deref() == Some(receipt.receipt_digest.as_str()) {
                tx.commit()?;
                return Ok(claim);
            }
            return Err(managed_storage_refusal(
                "managed_storage_release_replay_mismatch",
                "claim was released with another receipt",
            ));
        }
        if claim.state != ManagedStorageClaimState::CleanupPending {
            return Err(managed_storage_refusal(
                "managed_storage_claim_state",
                "only cleanup-pending claims can be released",
            ));
        }
        let mut chain = vec![(
            receipt.claim_id.clone(),
            ManagedStorageClaimState::CleanupPending,
        )];
        let mut child_id = receipt.claim_id.clone();
        loop {
            if chain.len() > MAX_MANAGED_STORAGE_ROWS_PER_REPOSITORY as usize {
                return Err(managed_storage_refusal(
                    "managed_storage_lineage_too_deep",
                    "root mutation lineage exceeds the bounded repository row limit",
                ));
            }
            if child_lineage.root_instance_id.as_deref() != Some(receipt.root_instance_id.as_str())
            {
                return Err(managed_storage_refusal(
                    "managed_storage_root_instance_mismatch",
                    "removal receipt does not match the root instance recorded throughout its lineage",
                ));
            }
            if child_id == receipt.claim_id && child_lineage.superseded_by_claim_id.is_some() {
                return Err(managed_storage_refusal(
                    "managed_storage_release_not_current",
                    "verified removal must refer to the current tip of the charged-root lineage",
                ));
            }
            let Some(predecessor_id) = child_lineage.predecessor_claim_id.clone() else {
                break;
            };
            let predecessor = load_managed_storage_claim(
                &tx,
                &receipt.repository,
                &receipt.filesystem_id,
                &predecessor_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_lineage_predecessor_missing",
                    "verified root lineage has a missing predecessor claim",
                )
            })?;
            let predecessor_lineage = load_managed_storage_lineage(
                &tx,
                &receipt.repository,
                &receipt.filesystem_id,
                &predecessor_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_lineage_predecessor_missing",
                    "verified root lineage has a missing predecessor metadata row",
                )
            })?;
            if predecessor.request.root_identity != receipt.root_identity
                || predecessor.request.materialization != claim.request.materialization
                || predecessor.state != ManagedStorageClaimState::Charged
                || predecessor.measured_bytes != Some(child_lineage.baseline_bytes)
                || predecessor_lineage.root_instance_id.as_deref()
                    != Some(receipt.root_instance_id.as_str())
                || predecessor_lineage.superseded_by_claim_id.as_deref() != Some(child_id.as_str())
            {
                return Err(managed_storage_refusal(
                    "managed_storage_lineage_invalid",
                    "verified root lineage has a mismatched root instance, byte baseline, or predecessor edge",
                ));
            }
            child_id = predecessor_id.clone();
            child_lineage = predecessor_lineage;
            chain.push((predecessor_id, ManagedStorageClaimState::Charged));
        }
        for (claim_id, expected_state) in &chain {
            let changed = tx.execute(
                "UPDATE managed_storage_claims
                 SET state='released',reserved_bytes=0,release_receipt_digest=?4,updated_at=?5
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3 AND state=?6",
                params![
                    receipt.repository,
                    receipt.filesystem_id,
                    claim_id,
                    receipt.receipt_digest,
                    now,
                    match expected_state {
                        ManagedStorageClaimState::CleanupPending => "cleanup_pending",
                        ManagedStorageClaimState::Charged => "charged",
                        _ => unreachable!("lineage release only includes charged rows"),
                    }
                ],
            )?;
            if changed != 1 {
                return Err(managed_storage_refusal(
                    "managed_storage_lineage_changed",
                    "a charged-root claim changed before atomic lineage release",
                ));
            }
        }
        claim = load_managed_storage_claim(
            &tx,
            &receipt.repository,
            &receipt.filesystem_id,
            &receipt.claim_id,
        )?
        .ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed storage claim disappeared during verified release".into(),
            )
        })?;
        tx.commit()?;
        Ok(claim)
    }
}
