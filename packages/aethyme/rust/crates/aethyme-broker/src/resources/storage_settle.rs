//! Reconciling and marking managed-storage claims.

use super::*;

impl HostResourceCoordinator {
    /// Record a complete inventory of a present root. Actual use is retained
    /// even above policy, so over-budget bytes cannot be hidden.
    pub(super) fn reconcile_managed_storage_claim(
        &mut self,
        request: &ManagedStorageClaimRequest,
        measured_bytes: u64,
        root_instance_id: Option<&str>,
        root_present: bool,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        validate_managed_storage_claim_request(request)?;
        let measured = managed_storage_i64("measured_bytes", measured_bytes)?;
        let digest = managed_storage_claim_digest(request)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
        })?;
        if claim.request_digest != digest || claim.request != *request {
            return Err(HostResourceError::IdempotencyMismatch(
                request.claim_id.clone(),
            ));
        }
        let lineage = load_managed_storage_lineage(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_lineage_missing",
                "reservation has no mutation lineage row",
            )
        })?;
        match claim.state {
            ManagedStorageClaimState::Charged
                if claim.measured_bytes == Some(measured_bytes)
                    && lineage.root_instance_id.as_deref() == root_instance_id =>
            {
                tx.commit()?;
                return Ok(claim);
            }
            ManagedStorageClaimState::Reserved | ManagedStorageClaimState::Uncertain => {}
            _ => {
                return Err(managed_storage_refusal(
                    "managed_storage_claim_state",
                    "only reserved or uncertain claims can be reconciled as present storage",
                ));
            }
        }
        if let Some(predecessor_id) = &lineage.predecessor_claim_id {
            if !root_present
                || root_instance_id.is_none()
                || root_instance_id != lineage.root_instance_id.as_deref()
            {
                return Err(managed_storage_refusal(
                    "managed_storage_mutation_root_changed",
                    "the charged root disappeared or was replaced during its mutation epoch",
                ));
            }
            let predecessor = load_managed_storage_claim(
                &tx,
                &request.repository,
                &request.filesystem_id,
                predecessor_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_predecessor_missing",
                    "the charged predecessor claim disappeared before settlement",
                )
            })?;
            let predecessor_lineage = load_managed_storage_lineage(
                &tx,
                &request.repository,
                &request.filesystem_id,
                predecessor_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_predecessor_lineage_missing",
                    "the charged predecessor has no lineage record",
                )
            })?;
            if predecessor.state != ManagedStorageClaimState::Charged
                || predecessor.measured_bytes != Some(lineage.baseline_bytes)
                || predecessor.request.materialization != request.materialization
                || predecessor.request.root_identity != request.root_identity
                || predecessor_lineage.superseded_by_claim_id.is_some()
                || predecessor_lineage.root_instance_id.as_deref() != root_instance_id
            {
                return Err(managed_storage_refusal(
                    "managed_storage_predecessor_stale",
                    "the predecessor charge no longer matches the mutation baseline",
                ));
            }
            let linked = tx.execute(
                "UPDATE managed_storage_claim_lineage
                 SET superseded_by_claim_id=?4,updated_at=?5
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3
                   AND superseded_by_claim_id IS NULL",
                params![
                    request.repository,
                    request.filesystem_id,
                    predecessor_id,
                    request.claim_id,
                    now
                ],
            )?;
            if linked != 1 {
                return Err(managed_storage_refusal(
                    "managed_storage_predecessor_stale",
                    "predecessor was superseded before mutation settlement",
                ));
            }
        }
        tx.execute(
            "UPDATE managed_storage_claims SET state='charged',reserved_bytes=0,
             measured_bytes=?4,updated_at=?5
             WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
            params![
                request.repository,
                request.filesystem_id,
                request.claim_id,
                measured,
                now
            ],
        )?;
        let lineage_updated = tx.execute(
            "UPDATE managed_storage_claim_lineage SET root_instance_id=?4,updated_at=?5
             WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
            params![
                request.repository,
                request.filesystem_id,
                request.claim_id,
                root_instance_id,
                now
            ],
        )?;
        if lineage_updated != 1 {
            return Err(managed_storage_refusal(
                "managed_storage_lineage_missing",
                "the reservation lineage disappeared before settlement",
            ));
        }
        claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed storage claim disappeared during reconciliation".into(),
            )
        })?;
        tx.commit()?;
        Ok(claim)
    }

    /// Preserve an allocation when its complete size or cleanup cannot be
    /// proved. Uncertain claims block new allocations for their repo/filesystem.
    pub(crate) fn mark_managed_storage_claim_uncertain(
        &mut self,
        request: &ManagedStorageClaimRequest,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        validate_managed_storage_claim_request(request)?;
        let digest = managed_storage_claim_digest(request)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
        })?;
        if claim.request_digest != digest || claim.request != *request {
            return Err(HostResourceError::IdempotencyMismatch(
                request.claim_id.clone(),
            ));
        }
        if claim.state == ManagedStorageClaimState::Released {
            return Err(managed_storage_refusal(
                "managed_storage_claim_released",
                "a released claim cannot become uncertain",
            ));
        }
        if claim.state != ManagedStorageClaimState::Uncertain {
            tx.execute(
                "UPDATE managed_storage_claims SET state='uncertain',updated_at=?4
                 WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
                params![
                    request.repository,
                    request.filesystem_id,
                    request.claim_id,
                    now
                ],
            )?;
            claim = load_managed_storage_claim(
                &tx,
                &request.repository,
                &request.filesystem_id,
                &request.claim_id,
            )?
            .ok_or_else(|| {
                HostResourceError::InvalidRequest(
                    "managed storage claim disappeared while marking it uncertain".into(),
                )
            })?;
        }
        tx.commit()?;
        Ok(claim)
    }

    /// Keep a measured charge while its exact root awaits verified cleanup.
    #[allow(
        dead_code,
        reason = "managed preparation cleanup consumer remains disabled pending ownership qualification"
    )]
    pub(crate) fn mark_managed_storage_cleanup_pending(
        &mut self,
        request: &ManagedStorageClaimRequest,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        validate_managed_storage_claim_request(request)?;
        let digest = managed_storage_claim_digest(request)?;
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal("managed_storage_claim_missing", "claim does not exist")
        })?;
        if claim.request_digest != digest || claim.request != *request {
            return Err(HostResourceError::IdempotencyMismatch(
                request.claim_id.clone(),
            ));
        }
        if load_managed_storage_lineage(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .is_some_and(|lineage| lineage.superseded_by_claim_id.is_some())
        {
            return Err(managed_storage_refusal(
                "managed_storage_release_not_current",
                "only the current charged-root lineage tip can enter cleanup-pending state",
            ));
        }
        match claim.state {
            ManagedStorageClaimState::CleanupPending => {
                tx.commit()?;
                return Ok(claim);
            }
            ManagedStorageClaimState::Charged => {}
            _ => {
                return Err(managed_storage_refusal(
                    "managed_storage_claim_state",
                    "only a measured charge can enter cleanup-pending state",
                ));
            }
        }
        tx.execute(
            "UPDATE managed_storage_claims SET state='cleanup_pending',updated_at=?4
             WHERE repository=?1 AND filesystem_id=?2 AND claim_id=?3",
            params![
                request.repository,
                request.filesystem_id,
                request.claim_id,
                now
            ],
        )?;
        claim = load_managed_storage_claim(
            &tx,
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )?
        .ok_or_else(|| {
            HostResourceError::InvalidRequest(
                "managed storage claim disappeared while queuing cleanup".into(),
            )
        })?;
        tx.commit()?;
        Ok(claim)
    }
}
