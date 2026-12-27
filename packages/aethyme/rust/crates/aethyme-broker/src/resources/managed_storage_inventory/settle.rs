//! Reconciling, marking and finishing a permit.

use super::*;

#[allow(
    dead_code,
    reason = "managed preparation consumer remains disabled until its ownership fences are qualified"
)]
impl<'a> ManagedStorageOwner<'a> {
    /// Reconcile one new materialization. The complete receipt never escapes
    /// the owner and is consumed immediately after a post-scan lease renewal.
    pub(crate) fn reconcile_new(
        &mut self,
        permit: ManagedStorageGrowthPermit,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        self.validate_permit(&permit)?;
        self.renew()?;
        let inventory = scan_complete(&self.root, &self.grant, &permit.request)?;
        self.renew()?;
        self.consume_inventory(&permit.request, inventory)
    }

    /// Recover a reserved or uncertain attempt after restart. This inventories
    /// and settles only; it never grants permission to start another write.
    pub(crate) fn reconcile_existing(
        &mut self,
        request: &ManagedStorageClaimRequest,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        self.validate_request(request)?;
        let existing = self
            .coordinator
            .managed_storage_claim(
                &request.repository,
                &request.filesystem_id,
                &request.claim_id,
            )?
            .ok_or_else(|| {
                managed_storage_refusal(
                    "managed_storage_claim_missing",
                    "there is no durable reservation to recover",
                )
            })?;
        if existing.request != *request {
            return Err(HostResourceError::IdempotencyMismatch(
                request.claim_id.clone(),
            ));
        }
        if !matches!(
            existing.state,
            super::super::ManagedStorageClaimState::Reserved
                | super::super::ManagedStorageClaimState::Uncertain
        ) {
            return Err(managed_storage_refusal(
                "managed_storage_claim_state",
                "recovery inventory is status-only unless the exact claim remains reserved or uncertain",
            ));
        }

        self.renew()?;
        let inventory = scan_complete(&self.root, &self.grant, request)?;
        self.renew()?;
        self.consume_inventory(request, inventory)
    }

    /// Retain the reservation as uncertain after failed or incomplete work.
    pub(crate) fn mark_uncertain(
        &mut self,
        permit: ManagedStorageGrowthPermit,
    ) -> Result<ManagedStorageClaim, HostResourceError> {
        self.validate_permit(&permit)?;
        self.renew()?;
        self.coordinator
            .mark_managed_storage_claim_uncertain(&permit.request)
    }

    pub(crate) fn finish(self) -> Result<HostResourceLease, HostResourceError> {
        self.coordinator.release(
            &self.grant.lease.lease_id,
            self.grant.lease.generation,
            &self.grant.ownership_token,
        )
    }
}
