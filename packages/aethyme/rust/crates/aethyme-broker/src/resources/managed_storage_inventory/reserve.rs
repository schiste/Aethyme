//! Backfilling a charge and reserving a mutation.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    /// Capture root-instance identity for an existing charged ledger row that
    /// has no lineage metadata yet. This only backfills a charge when a complete
    /// scan exactly matches persisted measured bytes; it never starts a write or
    /// adopts an untracked legacy cache root. Full pre-ledger root adoption needs
    /// a separate complete inventory and claim-creation path before activation.
    pub(crate) fn backfill_current_charge(
        &mut self,
        claim_id: &str,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        self.renew()?;
        let claim = self
            .coordinator
            .managed_storage_claim(&self.repository, self.root.filesystem_id(), claim_id)?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_claim_missing",
                    "there is no persisted claim to backfill",
                )
            })?;
        self.validate_request(&claim.request)?;
        if claim.state != super::super::ManagedStorageClaimState::Charged {
            return Err(managed_storage_refusal(
                "managed_storage_backfill_state",
                "only a measured charged claim can be backfilled",
            ));
        }
        let inventory = scan_complete(&self.root, &self.grant, &claim.request)?;
        self.renew()?;
        inventory.validate_for(&claim.request, &self.grant)?;
        if !inventory.root_present
            || inventory.root_instance_id.is_none()
            || claim.measured_bytes != Some(inventory.allocated_bytes)
        {
            return Err(managed_storage_refusal(
                "managed_storage_backfill_mismatch",
                "complete current inventory must match the exact persisted charge before backfill",
            ));
        }
        self.coordinator.backfill_managed_storage_lineage(
            &claim.request,
            inventory.allocated_bytes,
            inventory.root_instance_id.as_deref().ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_root_instance_missing",
                    "present root has no stable instance identity",
                )
            })?,
        )
    }

    /// Admit a new finite write to a previously charged cache root. The
    /// predecessor charge stays counted while the new claim reserves only its
    /// incremental growth. The same root and baseline are rescanned while the
    /// exact preparation-cache owner is held.
    pub(crate) fn reserve_mutation(
        &mut self,
        request: &ManagedStorageClaimRequest,
        predecessor_claim_id: &str,
    ) -> Result<ManagedStorageAdmission, HostResourceError> {
        self.validate_request(request)?;
        if predecessor_claim_id == request.claim_id {
            return Err(managed_storage_refusal(
                "managed_storage_self_predecessor",
                "a mutation claim cannot name itself as its charged predecessor",
            ));
        }
        self.renew()?;
        if let Some(existing) = self.coordinator.managed_storage_claim(
            &request.repository,
            &request.filesystem_id,
            &request.claim_id,
        )? {
            let lineage = super::super::load_managed_storage_lineage(
                &self.coordinator.conn,
                &request.repository,
                &request.filesystem_id,
                &request.claim_id,
            )?;
            if existing.request != *request
                || lineage
                    .as_ref()
                    .and_then(|row| row.predecessor_claim_id.as_deref())
                    != Some(predecessor_claim_id)
            {
                return Err(HostResourceError::IdempotencyMismatch(
                    request.claim_id.clone(),
                ));
            }
            return Ok(ManagedStorageAdmission::Existing(existing));
        }

        let predecessor = self
            .coordinator
            .managed_storage_claim(
                &request.repository,
                &request.filesystem_id,
                predecessor_claim_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_predecessor_missing",
                    "the charged predecessor claim does not exist",
                )
            })?;
        self.validate_request(&predecessor.request)?;
        if predecessor.state != super::super::ManagedStorageClaimState::Charged
            || predecessor.request.materialization != request.materialization
            || predecessor.request.root_identity != request.root_identity
        {
            return Err(managed_storage_refusal(
                "managed_storage_predecessor_stale",
                "mutation requires the current charged claim for this exact root",
            ));
        }
        let baseline_bytes = predecessor.measured_bytes.ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_predecessor_unmeasured",
                "predecessor has no measured size",
            )
        })?;
        let lineage = super::super::load_managed_storage_lineage(
            &self.coordinator.conn,
            &request.repository,
            &request.filesystem_id,
            predecessor_claim_id,
        )?
        .ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_backfill_required",
                "the predecessor root identity must be backfilled before mutation",
            )
        })?;
        if lineage.superseded_by_claim_id.is_some() || lineage.root_instance_id.is_none() {
            return Err(managed_storage_refusal(
                "managed_storage_predecessor_stale",
                "the predecessor is superseded or has no pinned root instance",
            ));
        }
        let inventory = scan_complete(&self.root, &self.grant, &predecessor.request)?;
        self.renew()?;
        inventory.validate_for(&predecessor.request, &self.grant)?;
        if !inventory.root_present
            || inventory.allocated_bytes != baseline_bytes
            || inventory.root_instance_id != lineage.root_instance_id
        {
            return Err(managed_storage_refusal(
                "managed_storage_mutation_baseline_changed",
                "the exact charged root no longer matches its measured baseline and instance",
            ));
        }
        let free_space_root = self.root.parent().to_path_buf();
        let root_instance_id = lineage.root_instance_id.ok_or_else(|| {
            managed_storage_refusal(
                "managed_storage_predecessor_unmeasured",
                "predecessor has no root-instance identity",
            )
        })?;
        let baseline = super::super::ManagedStorageMutationBaseline {
            predecessor_claim_id: predecessor_claim_id.to_owned(),
            measured_bytes: baseline_bytes,
            root_instance_id,
        };
        match self.coordinator.reserve_managed_storage_mutation_with_probe(
            request,
            || {
                crate::disk_headroom::available_bytes(&free_space_root).ok_or_else(|| {
                    managed_storage_refusal(
                        "managed_storage_free_bytes_unknown",
                        "filesystem free space could not be measured; mutation reservation is refused",
                    )
                })
            },
            baseline,
        )? {
            ManagedStorageReservationResult::Created(_) => Ok(
                ManagedStorageAdmission::Materialize(ManagedStorageGrowthPermit {
                    request: request.clone(),
                    lease_id: self.grant.lease.lease_id.clone(),
                    generation: self.grant.lease.generation,
                }),
            ),
            ManagedStorageReservationResult::Existing(claim) => {
                Ok(ManagedStorageAdmission::Existing(claim))
            }
        }
    }
}
